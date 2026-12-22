use crate::{
    STATIC_EXTENSION_AUTOREGISTER_LIB, bundled_cache, is_compiler, link_static_extension_autoregister,
    link_windows_system_libs, static_extension_autoregister_build, win_target, write_bindings,
};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

#[derive(serde::Deserialize)]
struct Sources {
    cpp_files: HashSet<String>,
    include_dirs: HashSet<String>,
}

#[derive(serde::Deserialize)]
struct Manifest {
    base: Sources,
    extensions: HashMap<String, Sources>,
}

fn add_extension(
    manifest: &Manifest,
    extension: &str,
    cpp_files: &mut HashSet<String>,
    include_dirs: &mut HashSet<String>,
) {
    let sources = manifest.extensions.get(extension).unwrap_or_else(|| {
        let mut available = manifest.extensions.keys().cloned().collect::<Vec<_>>();
        available.sort();
        panic!(
            "extension `{extension}` is missing from duckdb manifest; available extensions: {}",
            available.join(", ")
        );
    });
    cpp_files.extend(sources.cpp_files.clone());
    include_dirs.extend(sources.include_dirs.clone());
}

fn extension_enabled(extension: &str) -> bool {
    // Review build_bundled_cmake::enabled_extensions when changing this gate;
    // the backend mechanisms and supported extension sets intentionally differ.
    extension == "core_functions"
        || (extension == "parquet" && cfg!(feature = "parquet"))
        || (extension == "json" && cfg!(feature = "json"))
        || (extension == "icu" && cfg!(feature = "bundled-icu"))
}

const STATIC_EXTENSION_AUTOREGISTER: &str = "duckdb/extension/loader/static_extension_autoregister.cpp";

pub fn main(out_dir: &str) {
    let source_root = crate::bundled_sources::unpack(Path::new("duckdb.tar.gz"), Path::new(out_dir))
        .expect("unpacking bundled DuckDB sources");

    let include_path = source_root.join("duckdb/src/include");
    write_bindings(&include_path, out_dir);

    let manifest_file = std::fs::File::open(source_root.join("duckdb/manifest.json")).expect("manifest file");
    let manifest: Manifest = serde_json::from_reader(manifest_file).expect("reading manifest file");

    let mut cpp_files = HashSet::new();
    let mut include_dirs = HashSet::new();
    let mut extensions = manifest
        .extensions
        .keys()
        .filter(|name| extension_enabled(name))
        .cloned()
        .collect::<Vec<String>>();
    extensions.sort();

    cpp_files.extend(manifest.base.cpp_files.clone());
    include_dirs.extend(manifest.base.include_dirs.iter().cloned());

    let mut cfg = cc::Build::new();

    for extension in &extensions {
        add_extension(&manifest, extension, &mut cpp_files, &mut include_dirs);
        cfg.define(
            &format!("DUCKDB_EXTENSION_{}_LINKED", extension.to_uppercase()),
            Some("1"),
        );
    }
    cfg.define("DUCKDB_EXTENSION_AUTOINSTALL_DEFAULT", "1");
    cfg.define("DUCKDB_EXTENSION_AUTOLOAD_DEFAULT", "1");

    println!("cargo:rerun-if-changed=duckdb.tar.gz");

    // Brightfield: configured here and compiled below, once the stored builds
    // have been looked through.
    let autoregister = cpp_files.remove(STATIC_EXTENSION_AUTOREGISTER).then(|| {
        let source = source_root.join(STATIC_EXTENSION_AUTOREGISTER);
        let wrapper = source_root.join(crate::bundled_sources::AUTOREGISTER_WRAPPER);
        static_extension_autoregister_build(source.parent().expect("autoregister source directory"), &wrapper)
    });

    let mut include_dirs: Vec<_> = include_dirs.into_iter().collect();
    include_dirs.sort();
    cfg.include(source_root.join("duckdb"));
    cfg.includes(include_dirs.iter().map(|dir| source_root.join("duckdb").join(dir)));

    let mut cpp_files_vec: Vec<String> = cpp_files.into_iter().collect();
    cpp_files_vec.sort();
    for f in cpp_files_vec.iter().map(|file| source_root.join(file)) {
        cfg.file(f);
    }

    // DuckDB 2.0 requires C++17 (mirrors CMAKE_CXX_STANDARD in duckdb-sources/CMakeLists.txt).
    cfg.cpp(true)
        .flag_if_supported("-std=c++17")
        .flag_if_supported("/std:c++17")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/bigobj")
        .warnings(false)
        .flag_if_supported("-w");

    // Enable C++ exceptions on MSVC: without /EHsc, exception handling is off, the
    // C API's try/catch blocks are inert, and a thrown exception (e.g. invalid-UTF-8
    // CSV read) aborts with STATUS_STACK_BUFFER_OVERRUN (#774). Hard flag, not
    // flag_if_supported, so a spurious probe miss can't silently drop it. gcc/clang
    // enable exceptions by default and reject /EHsc, so gate on MSVC. Mirrors
    // build_bundled_cmake.rs.
    if win_target() && is_compiler("msvc") {
        cfg.flag("/EHsc");
    }

    let is_debug = match std::env::var("DEBUG") {
        Ok(v) => v != "false" && v != "0",
        Err(_) => false,
    };
    // Mirror DuckDB's CMake build types: Debug defines DEBUG (enables D_ASSERT
    // and the debug-only verification paths), Release defines NDEBUG. DuckDB's
    // sources assume exactly one of the two is set.
    if is_debug {
        cfg.define("DEBUG", None);
    } else {
        cfg.define("NDEBUG", None);
    }

    if win_target() {
        cfg.define("DUCKDB_BUILD_LIBRARY", None);
    }

    // Brightfield: link a build of this same recipe that some checkout has
    // already compiled, when the store holds one. See bundled_cache.rs.
    let stored = StoredBuild::find(&cfg, autoregister.as_ref(), &source_root, &cpp_files_vec);
    if let Some(entry) = stored.as_ref().and_then(StoredBuild::entry) {
        link_stored(&entry, autoregister.is_some());
        return;
    }

    if let Some(autoregister) = &autoregister {
        autoregister.compile(STATIC_EXTENSION_AUTOREGISTER_LIB);
        link_static_extension_autoregister(Path::new(out_dir));
    }
    cfg.compile("duckdb");
    if let Some(stored) = stored {
        stored.keep(Path::new(out_dir));
    }

    // `cc` does not link DuckDB's Windows system libs automatically (e.g. unresolved
    // `RmStartSession` from the Restart Manager). See link_windows_system_libs.
    if win_target() {
        link_windows_system_libs();
    }

    println!("cargo:lib_dir={out_dir}");
}

/// The file `cc` archives a library named `name` into, on the Unix targets the
/// store is used for.
fn library_file(name: &str) -> String {
    format!("lib{name}.a")
}

/// This build's place in the store of finished builds: its key, and the lock
/// that keeps a second build of the same key waiting until this one has
/// stored its result.
struct StoredBuild {
    root: PathBuf,
    key: String,
    recipe: String,
    libraries: Vec<String>,
    _lock: Option<fs::File>,
}

impl StoredBuild {
    /// `None` when the store is off, or when something that decides the
    /// compiled output could not be read, and then the build compiles as the
    /// published crate does.
    fn find(
        cfg: &cc::Build,
        autoregister: Option<&cc::Build>,
        source_root: &Path,
        cpp_files: &[String],
    ) -> Option<Self> {
        println!("cargo:rerun-if-env-changed={}", bundled_cache::SETTING);
        println!("cargo:rerun-if-env-changed=CI");
        let root = bundled_cache::store_root(
            env::var_os(bundled_cache::SETTING).as_deref(),
            env::var_os("CI").as_deref(),
            env::var_os("HOME").as_deref(),
            env::var_os("CARGO_CFG_UNIX").is_some(),
        )?;

        let mut recipe = bundled_cache::Recipe::new();
        recipe.push("duckdb.tar.gz", &fs::read("duckdb.tar.gz").ok()?);
        let scripts: [(&str, &[u8]); 5] = [
            ("build.rs", include_bytes!("build.rs")),
            ("build_bundled_cc.rs", include_bytes!("build_bundled_cc.rs")),
            ("bundled_cache.rs", include_bytes!("bundled_cache.rs")),
            ("src/bundled_sources.rs", include_bytes!("src/bundled_sources.rs")),
            (
                "static_extension_autoregister_rs.cpp",
                include_bytes!("static_extension_autoregister_rs.cpp"),
            ),
        ];
        for (name, bytes) in scripts {
            recipe.push(name, bytes);
        }
        recipe.push("version", env!("CARGO_PKG_VERSION").as_bytes());
        recipe.push("files", cpp_files.join("\n").as_bytes());
        for (name, build) in [("duckdb", Some(cfg)), (STATIC_EXTENSION_AUTOREGISTER_LIB, autoregister)] {
            let Some(build) = build else { continue };
            let compiler = build.try_get_compiler().ok()?;
            let relative =
                |text: &std::ffi::OsStr| bundled_cache::relative_to_source(&text.to_string_lossy(), source_root);
            recipe.push(
                &format!("{name} compiler"),
                relative(compiler.path().as_os_str()).as_bytes(),
            );
            let arguments: Vec<String> = compiler.args().iter().map(|argument| relative(argument)).collect();
            recipe.push(&format!("{name} arguments"), arguments.join("\n").as_bytes());
            let environment: Vec<String> = compiler
                .env()
                .iter()
                .map(|(key, value)| format!("{}={}", relative(key), relative(value)))
                .collect();
            recipe.push(&format!("{name} environment"), environment.join("\n").as_bytes());
            // An updated compiler keeps its path, so its own account of itself is part of the recipe.
            let mut version = Command::new(compiler.path());
            version
                .arg("--version")
                .envs(compiler.env().iter().map(|(key, value)| (key, value)));
            let version = version.output().ok().filter(|output| output.status.success())?;
            recipe.push(
                &format!("{name} compiler version"),
                &[version.stdout, version.stderr].concat(),
            );
            // Where it looks for headers, which the system's own can change under one compiler.
            let mut search = Command::new(compiler.path());
            search.args(["-x", "c++", "-E", "-v", "/dev/null"]);
            search.envs(compiler.env().iter().map(|(key, value)| (key, value)));
            let search = search.output().ok().filter(|output| output.status.success())?;
            let search = bundled_cache::include_search_list(&String::from_utf8_lossy(&search.stderr))?;
            recipe.push(&format!("{name} header search"), search.as_bytes());
        }
        for variable in bundled_cache::INHERITED {
            println!("cargo:rerun-if-env-changed={variable}");
        }
        bundled_cache::push_inherited(&mut recipe, |name| env::var_os(name));
        if env::var("CARGO_CFG_TARGET_VENDOR").is_ok_and(|vendor| vendor == "apple") {
            // The SDK's path is often a link with no version in it.
            let sdk = Command::new("xcrun").arg("--show-sdk-version").output();
            let sdk = sdk.ok().filter(|output| output.status.success())?;
            recipe.push("sdk version", &sdk.stdout);
        }
        for variable in ["TARGET", "OPT_LEVEL", "DEBUG"] {
            recipe.push(variable, env::var(variable).ok()?.as_bytes());
        }

        let mut libraries = vec![library_file("duckdb")];
        if autoregister.is_some() {
            libraries.push(library_file(STATIC_EXTENSION_AUTOREGISTER_LIB));
        }
        let key = recipe.key();
        // Without the lock two builds may compile the same recipe at once, and
        // the store keeps whichever finishes first.
        let lock = bundled_cache::lock(&root, &key).ok();
        Some(Self {
            root,
            key,
            recipe: recipe.text().to_owned(),
            libraries,
            _lock: lock,
        })
    }

    /// The finished build of this recipe, when the store holds one.
    fn entry(&self) -> Option<PathBuf> {
        let libraries: Vec<&str> = self.libraries.iter().map(String::as_str).collect();
        bundled_cache::lookup(&self.root, &self.key, &libraries)
    }

    /// Put the libraries just compiled into `out_dir` in the store. A failure
    /// costs the next checkout a compile, not this build its result.
    fn keep(self, out_dir: &Path) {
        let built: Vec<PathBuf> = self.libraries.iter().map(|library| out_dir.join(library)).collect();
        let built: Vec<&Path> = built.iter().map(PathBuf::as_path).collect();
        match bundled_cache::store(&self.root, &self.key, &self.recipe, &built) {
            Ok(_) => bundled_cache::prune(&self.root, &self.key, bundled_cache::MAX_AGE, SystemTime::now()),
            Err(err) => println!(
                "cargo:warning=could not keep the DuckDB build in {}: {err}",
                self.root.display()
            ),
        }
    }
}

/// Print for cargo what `cc` prints after compiling, for the libraries in
/// `entry`.
fn link_stored(entry: &Path, autoregister: bool) {
    if autoregister {
        link_static_extension_autoregister(entry);
    }
    println!("cargo:rustc-link-search=native={}", entry.display());
    println!("cargo:rustc-link-lib=static=duckdb");
    if let Some(stdlib) = cpp_stdlib() {
        println!("cargo:rustc-link-lib={stdlib}");
    }
    // Run again, and so compile, if the entry is removed from the store.
    println!(
        "cargo:rerun-if-changed={}",
        entry.join(library_file("duckdb")).display()
    );
    println!("cargo:lib_dir={}", entry.display());
}

/// The C++ standard library `cc` links after a C++ compile on a Unix target:
/// `CXXSTDLIB`, in the forms `cc` reads it, and otherwise the target's own.
fn cpp_stdlib() -> Option<String> {
    let target = env::var("TARGET").unwrap_or_default();
    let kind = if env::var("HOST").is_ok_and(|host| host == target) {
        "HOST"
    } else {
        "TARGET"
    };
    let names = [
        format!("CXXSTDLIB_{target}"),
        format!("CXXSTDLIB_{}", target.replace(['-', '.'], "_")),
        format!("{kind}_CXXSTDLIB"),
        "CXXSTDLIB".to_owned(),
    ];
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(stdlib) = names.iter().find_map(|name| env::var(name).ok()) {
        return Some(stdlib).filter(|stdlib| !stdlib.is_empty());
    }
    let cfg = |name: &str| env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
    let (vendor, os, target_env) = (cfg("VENDOR"), cfg("OS"), cfg("ENV"));
    let stdlib = if vendor == "apple"
        || matches!(os.as_str(), "freebsd" | "openbsd" | "aix" | "wasi")
        || (os == "linux" && target_env == "ohos")
    {
        "c++"
    } else if os == "android" {
        "c++_shared"
    } else {
        "stdc++"
    };
    Some(stdlib.to_owned())
}
