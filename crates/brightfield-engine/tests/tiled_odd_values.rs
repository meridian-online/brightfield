//! `denseLine` and `rasterTile` read an odd value of an option, such as a
//! `pixelSize` of 0, as they did before the densities took the same options.

use brightfield_spec::ast::ParamNode;
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::binding::ParamValues;
use brightfield_sql::emit::emit_query;
use duckdb::Connection;

/// The cells `options` gives `mark`, as how many there are and a digest of them:
/// where each is and its density. `held` is what the param `p` holds.
fn cells(conn: &Connection, mark: &str, options: &str, held: &str) -> Result<String, String> {
    let text = format!(
        "params:\n  p: {held}\ndata:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
         - {{ mark: {mark}, data: {{ from: t }}, x: x, y: y, {options} }}\n"
    );
    let spec = parse_spec(&text, Format::Yaml)
        .map_err(|e| e.to_string())?
        .spec;
    let params = spec.params.iter().filter_map(|(name, held)| match held {
        ParamNode::Value(value) => Some((name.clone(), value.clone())),
        _ => None,
    });
    let params = ParamValues::from_iter(params);
    let query = emit_query(&spec, 0, Some(&params), None).map_err(|e| e.to_string())?;
    let text = format!(
        "SELECT __bf_grid_nx::BIGINT, __bf_grid_ny::BIGINT, __bf_grid_i::BIGINT, \
         __bf_grid_j::BIGINT, __bf_count FROM ({})",
        query.sql
    );
    let mut query = conn.prepare(&text).map_err(|e| e.to_string())?;
    let rows = query
        .query_map([], |r| {
            let at: [i64; 4] = [r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?];
            Ok((at, r.get::<_, f64>(4)?))
        })
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| e.to_string())?;
    let mut digest = 0xcbf2_9ce4_8422_2325_u64;
    for (at, density) in &rows {
        for byte in format!("{at:?} {density:.6};").bytes() {
            digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let grid = rows.first().map_or([0, 0], |(at, _)| [at[0], at[1]]);
    Ok(format!(
        "{}x{} {} {digest:016x}",
        grid[0],
        grid[1],
        rows.len()
    ))
}

fn table() -> Connection {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch(
        "CREATE TABLE t AS SELECT (i * 37 % 101) / 4.0 AS x, \
         (i * i * 13 % 97) - 20.5 AS y FROM range(60) AS r(i);",
    )
    .expect("the table is made");
    conn
}

/// Each line is a mark, the option it writes, what the param `p` holds, and the
/// cells the chart had. They were recorded from the code as it was before the
/// densities read these options, and not from the code under test.
const BEFORE: &str = include_str!("data/tiled_odd_values.txt");

#[test]
fn an_odd_value_gives_the_cells_it_always_gave() {
    let conn = table();
    let mut wrong = Vec::new();
    for line in BEFORE.lines() {
        let [mark, options, held, before] = line.split(" | ").collect::<Vec<_>>()[..] else {
            panic!("{line}");
        };
        let now = cells(&conn, mark, options, held);
        if now.as_deref() != Ok(before) {
            wrong.push(format!("{line}, and not {now:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A param DuckDB could not read as a number or a switch failed the whole chart.
/// It now leaves the mark's own default, as the same value in the file does.
#[test]
fn a_param_that_cannot_be_read_leaves_the_default() {
    let conn = table();
    for mark in ["denseLine", "rasterTile"] {
        let plain = cells(&conn, mark, "dx: 0", "1");
        assert!(plain.is_ok(), "{plain:?}");
        for key in ["pixelSize", "width", "height", "pad"] {
            for held in ["abc", "[3]", ".inf"] {
                let now = cells(&conn, mark, &format!("{key}: $p"), held);
                assert_eq!(now, plain, "{mark} {key}: {held}");
            }
        }
    }
    let tile = |options: &str, held: &str| cells(&conn, "rasterTile", options, held);
    for held in ["[.inf]", "[.nan]", "[.inf, .nan]"] {
        assert_eq!(tile("origin: $p", held), tile("dx: 0", "1"), "{held}");
    }
    let plain = cells(&conn, "denseLine", "dx: 0", "1");
    for held in ["max", "[0]"] {
        let now = cells(&conn, "denseLine", "normalize: $p", held);
        assert_eq!(now, plain, "normalize: {held}");
    }
}

/// DuckDB makes no list of a number beside a word, and an infinite or NaN end
/// reaches it as one.
#[test]
fn an_origin_of_a_number_beside_a_word_fails_the_chart() {
    let conn = table();
    for held in ["[5, x]", "[3, .inf]", "[.nan, 2.5]"] {
        let now = cells(&conn, "rasterTile", "origin: $p", held);
        assert!(now.is_err(), "{held}: {now:?}");
    }
}
