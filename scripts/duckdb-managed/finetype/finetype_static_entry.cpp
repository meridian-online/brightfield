// The entry point DuckDB calls to load FineType statically.
//
// FineType's DuckDB extension (v0.6.69+) is written in Rust against DuckDB
// 2.0's v2 C extension API (`finetype-duckdb-sys`), which calls DuckDB through
// the function-pointer table a loaded extension asks for with `input->get_api`.
// DuckDB 2.0 loads a statically linked v2 C API extension with `get_api` null,
// since it expects such an extension to call DuckDB's C functions directly
// (DuckDB::LoadStaticCAPIExtensionV2 in src/main/extension/extension_load.cpp).
// So FineType, as built, cannot load statically on its own.
//
// This entry point wraps FineType's own, `finetype_init_c_api_v2`, and hands it
// an input whose `get_api` returns the table DuckDB gives a loaded extension
// file: CreateAPIv2() from duckdb/main/capi_v2/extension_api_v2.hpp. FineType
// sees what it sees when loaded from finetype.duckdb_extension, including v2's
// built-in system-catalog table macros (which are never written to any database
// file and are present on read-only databases).
#define DUCKDB_V2_API_ALLOW_UNSTABLE 1
#include "duckdb/main/capi_v2/extension_api_v2.hpp"

#include <cstring>
#include <string>

extern "C" void finetype_init_c_api_v2(duckdb_v2_extension_input *input);

namespace {

thread_local duckdb_v2_error_info_handle *current_err = nullptr;

struct ErrorSlotGuard {
	duckdb_v2_error_info_handle *previous;
	explicit ErrorSlotGuard(duckdb_v2_error_info_handle *slot) : previous(current_err) {
		current_err = slot;
	}
	~ErrorSlotGuard() {
		current_err = previous;
	}
};

void RecordError(const std::string &message) {
	if (!current_err || !*current_err) {
		return;
	}
	duckdb_v2_error_info_set_code(*current_err, DUCKDB_V2_ERROR_INPUT_INVALID);
	duckdb_v2_str text {message.c_str(), static_cast<idx_t>(message.size())};
	duckdb_v2_error_info_set_text(*current_err, &text);
}

// The v2 C API table for the DuckDB release this library is built from. Because
// DuckDB 2.0's v2 C API is unstable (C_STRUCT_UNSTABLE), FineType's vendored
// bindings match one exact DuckDB release; refuse any other version string and
// record the error in DuckDB's error slot (DuckDB's static v2 loader skips the
// `api_requested` check, so returning null without setting the error slot would
// silently succeed with zero functions registered).
const void *GetAPIv2(duckdb_v2_extension_handle, const char *version) {
	static duckdb_ext_api_v2 api = CreateAPIv2();
	duckdb_v2_str running {nullptr, 0};
	duckdb_v2_error_info_handle version_err = nullptr;
	if (duckdb_v2_library_version(&running, &version_err) != DUCKDB_V2_ERROR_NONE || !running.ptr) {
		if (version_err) {
			duckdb_v2_error_info_destroy(&version_err);
		}
		RecordError("FineType static wrapper could not read DuckDB's library version");
		return nullptr;
	}
	std::string expected(running.ptr, static_cast<size_t>(running.len));
	if (!version || expected != version) {
		RecordError("FineType asked for v2 C API version '" + std::string(version ? version : "<null>") +
		            "', but this managed DuckDB is '" + expected + "'");
		return nullptr;
	}
	return &api;
}

} // namespace

extern "C" void brightfield_finetype_static_init(duckdb_v2_extension_input *input) {
	if (!input) {
		return;
	}
	ErrorSlotGuard guard(input->err);
	duckdb_v2_extension_input wrapped = *input;
	wrapped.get_api = GetAPIv2;
	finetype_init_c_api_v2(&wrapped);
}
