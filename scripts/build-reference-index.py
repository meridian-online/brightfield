#!/usr/bin/env python3
"""Build Brightfield's compact reference-dataset discovery index from Meridian's open lake.

Reads `meta.descriptors`, `meta.fields`, and snapshot publication records from
`https://openlake.meridian.online/catalog/open.ducklake`, extracts distinct
canonical keys from each live reference Parquet file, builds deduplicated
compact Bloom and prefix-Bloom filters, and writes gzipped JSON to
`crates/brightfield-shell/assets/reference-index.json.gz`.

The Bloom filter hash function uses deterministic SHA-256 double hashing
(`h1 = u64_le(d[0..8])`, `h2 = u64_le(d[8..16]) | 1`,
`bit_i = (h1 + i * h2) % num_bits`, LSB-first bit order) matching
`crates/brightfield-shell/src/reference_joins/index.rs` bit-for-bit.
"""

from __future__ import annotations

import argparse
import base64
import gzip
import hashlib
import json
import math
import re
import shutil
import subprocess
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

CATALOG_URL = "https://openlake.meridian.online/catalog/open.ducklake"
USER_AGENT = "brightfield-reference-index-builder"
HEX64 = re.compile(r"^[0-9a-f]{64}$")

# Tables in open.ducklake that are auxiliary crosswalks, land masks, or synthetic
# search-title tables rather than explorer-facing reference lookups.
EXCLUDED_TABLES = {
    "naturalearth.land_50m",
    "library.edgar_lei",
    "bls.soc_2010_to_2018",
    "bls.soc_2018_titles",
    "census.naics_2017_to_2022",
    "census.naics_2022_titles",
    "census.schedule_b_2021_to_2022",
    "ons.soc_2010_to_2020",
    "ons.soc_2020_titles",
}

BUNDLED_TABLES = {
    "naturalearth.countries_110m",
    "naturalearth.country_names",
}

# Shared filter IDs for datasets that share an identical key domain.
SHARED_FILTER_IDS: dict[tuple[str, str], str] = {
    ("abs.poa_2021", "poa_code"): "au_poa_2021",
    ("abs.poa_2021_outlines", "poa_code"): "au_poa_2021",
    ("abs.seifa_poa_2021", "poa_code"): "au_poa_2021",
    ("census.zcta_2020", "zcta"): "us_zcta_2020",
    ("census.zcta_2020_outlines", "zcta"): "us_zcta_2020",
    ("census.acs_zcta", "zcta"): "us_zcta_2020",
}

# Multi-million-row datasets use a compact prefix Bloom filter rather than a
# multi-megabyte full-key Bloom filter.
PREFIX_FILTER_RULES: dict[tuple[str, str], str] = {
    ("ons.postcodes_gb", "postcode"): "gb_sector",
    ("gleif.lei", "lei"): "lei_lou_mod97",
    ("fda.ndc", "code"): "ndc_labeler",
}

# Per-(table, column) normalisation rule overrides.
NORMALISATION_OVERRIDES: dict[tuple[str, str], str] = {
    ("ons.postcodes_gb", "postcode"): "gb_postcode",
    ("census.zcta_2020", "zcta"): "us_zip5",
    ("census.zcta_2020_outlines", "zcta"): "us_zip5",
    ("census.acs_zcta", "zcta"): "us_zip5",
    ("abs.poa_2021", "poa_code"): "au_postcode4",
    ("abs.poa_2021_outlines", "poa_code"): "au_postcode4",
    ("abs.seifa_poa_2021", "poa_code"): "au_postcode4",
    ("census.fips", "code"): "fips_code",
    ("ons.soc_2020", "code"): "fixed_width_4",
    ("naturalearth.country_names", "name_key"): "country_name_fold",
    ("fda.ndc", "code"): "plain_trim",
}

# Column-name hints used for guarded generic recall and postcode fallback when
# spreadsheets drop leading zeros.
NAME_HINTS: dict[tuple[str, str], list[str]] = {
    ("ons.postcodes_gb", "postcode"): ["postcode", "post_code", "postal_code", "postal", "uk_postcode", "gb_postcode"],
    ("census.zcta_2020", "zcta"): ["zip", "zipcode", "zip_code", "zcta", "postal_code", "postcode"],
    ("census.zcta_2020_outlines", "zcta"): ["zip", "zipcode", "zip_code", "zcta", "postal_code"],
    ("census.acs_zcta", "zcta"): ["zip", "zipcode", "zip_code", "zcta", "postal_code"],
    ("abs.poa_2021", "poa_code"): ["postcode", "post_code", "postal_code", "poa", "poa_code", "au_postcode"],
    ("abs.poa_2021_outlines", "poa_code"): ["postcode", "post_code", "postal_code", "poa", "poa_code"],
    ("abs.seifa_poa_2021", "poa_code"): ["postcode", "post_code", "postal_code", "poa", "poa_code"],
    ("census.fips", "code"): ["fips", "fips_code", "county_fips", "state_fips", "geoid"],
    ("bls.soc_2018", "code"): ["soc", "soc_code", "soc_2018", "occupation_code"],
    ("ons.soc_2020", "code"): ["soc", "soc_code", "soc_2020", "uk_soc", "occupation_code"],
    ("mhclg.imd_england", "lsoa_code"): ["lsoa", "lsoa_code", "lsoa21cd", "lsoa11cd"],
    ("welsh_government.wimd", "lsoa_code"): ["lsoa", "lsoa_code", "lsoa21cd", "lsoa11cd"],
    ("sec.company_tickers_exchange", "cik"): ["cik", "sec_cik"],
    ("sec.submissions", "cik"): ["cik", "sec_cik"],
    ("naturalearth.states_provinces_10m", "adm1_code"): ["adm1", "adm1_code", "state_code", "province_code"],
    ("geoboundaries.adm2_simplified", "shape_id"): ["shape_id", "shapeid", "adm2_id"],
    ("geoboundaries.adm3_simplified", "shape_id"): ["shape_id", "shapeid", "adm3_id"],
}

# Natural Earth country tables expose both iso_a3 and iso_a2 as joinable keys.
COUNTRY_TABLES = {
    "naturalearth.countries_110m",
    "naturalearth.countries_50m",
    "naturalearth.countries_10m",
}

BLOOM_BITS_PER_KEY = 10
BLOOM_HASHES = 7
MIN_BLOOM_BITS = 256
MAX_INDEX_GZ_BYTES = 1_500_000


def find_duckdb(explicit: str | None) -> str:
    if explicit:
        return explicit
    repo_cli = Path("target/duckdb-cli/duckdb")
    if repo_cli.is_file():
        return str(repo_cli)
    found = shutil.which("duckdb")
    if found:
        return found
    raise SystemExit("error: duckdb CLI not found; pass --duckdb or install duckdb")


def duck_json(duckdb_bin: str, sql: str) -> list[dict[str, Any]]:
    proc = subprocess.run(
        [duckdb_bin, "-json", "-c", sql],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"duckdb failed ({proc.returncode}): {proc.stderr.strip()}")
    text = proc.stdout.strip()
    if not text:
        return []
    return json.loads(text)


def head_length(url: str) -> int:
    req = urllib.request.Request(url, method="HEAD", headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=30) as resp:
        cl = resp.headers.get("Content-Length")
        if not cl or not cl.isdigit():
            raise RuntimeError(f"{url}: missing Content-Length header")
        return int(cl)


def fetch_json(url: str) -> Any | None:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.loads(resp.read())
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return None
        raise


def sha256_url_from_snapshots(
    table: str,
    url: str,
    snapshots: list[dict[str, Any]],
    log_cache: dict[str, Any],
) -> tuple[str, int]:
    """Find the published sha256 and byte length of `url` from DuckLake snapshots."""
    for snap in snapshots:
        raw = snap.get("commit_extra_info")
        if not raw:
            continue
        try:
            info = json.loads(raw) if isinstance(raw, str) else raw
        except ValueError:
            continue
        if not isinstance(info, dict):
            continue
        names = [
            t.get("table") if "." in str(t.get("table", "")) else f"main.{t.get('table')}"
            for t in (info.get("tables") or [])
            if isinstance(t, dict) and isinstance(t.get("table"), str)
        ]
        if table not in names:
            continue
        # Prefer explicit `copies` recorded directly on the snapshot commit info.
        for copy in info.get("copies") or []:
            if (
                isinstance(copy, dict)
                and copy.get("url") == url
                and isinstance(copy.get("sha256"), str)
                and HEX64.match(copy["sha256"])
                and isinstance(copy.get("bytes"), int)
                and copy["bytes"] > 0
            ):
                return copy["sha256"], copy["bytes"]
        # Fall back to the snapshot's run log.
        log_url = info.get("run_log") or info.get("run_record")
        if isinstance(log_url, str) and log_url.startswith(("http://", "https://")):
            if log_url not in log_cache:
                log_cache[log_url] = fetch_json(log_url)
            log = log_cache[log_url]
            if isinstance(log, dict):
                for step in log.get("steps") or []:
                    report = step.get("report") if isinstance(step, dict) else None
                    if not isinstance(report, dict):
                        continue
                    own = report.get("run_log") or report.get("run_record")
                    if not isinstance(own, str) or not own or not log_url.endswith(own):
                        continue
                    base = log_url[: -len(own)]
                    if not url.startswith(base):
                        continue
                    key = url[len(base) :]
                    for u in report.get("uploaded") or []:
                        if (
                            isinstance(u, dict)
                            and u.get("key") == key
                            and isinstance(u.get("sha256"), str)
                            and HEX64.match(u["sha256"])
                        ):
                            size = u.get("bytes")
                            if not isinstance(size, int) or size <= 0:
                                size = head_length(url)
                            return u["sha256"], size
    # Fallback: read the served datapackage.json on meridian.online.
    ns, name = table.split(".", 1)
    dp_url = f"https://meridian.online/datasets/{ns}/{name}/datapackage.json"
    dp = fetch_json(dp_url)
    if isinstance(dp, dict):
        res = (dp.get("resources") or [{}])[0]
        h = str(res.get("hash") or "")
        b = res.get("bytes")
        if h.startswith("sha256:") and HEX64.match(h[7:]) and isinstance(b, int) and b > 0:
            return h[7:], b
    raise RuntimeError(f"could not determine sha256 and bytes for {table} ({url})")


def build_bloom(keys: set[str], bits_per_key: int = BLOOM_BITS_PER_KEY, num_hashes: int = BLOOM_HASHES) -> dict[str, Any]:
    n = max(len(keys), 1)
    num_bits = max(MIN_BLOOM_BITS, ((n * bits_per_key + 7) // 8) * 8)
    buf = bytearray(num_bits // 8)
    for key in sorted(keys):
        digest = hashlib.sha256(key.encode("utf-8")).digest()
        h1 = int.from_bytes(digest[0:8], "little")
        h2 = int.from_bytes(digest[8:16], "little") | 1
        for i in range(num_hashes):
            bit = (h1 + i * h2) % num_bits
            buf[bit >> 3] |= 1 << (bit & 7)
    return {
        "num_bits": num_bits,
        "num_hashes": num_hashes,
        "bits_b64": base64.b64encode(bytes(buf)).decode("ascii"),
    }


def extract_prefix(rule: str, canonical: str) -> str | None:
    if rule == "gb_sector":
        # Canonical GB postcode: "SW1A 1AA" -> drop last 2 letters -> "SW1A 1"
        if len(canonical) >= 6 and canonical[-4] == " ":
            return canonical[:-2]
        return None
    if rule == "lei_lou_mod97":
        if len(canonical) == 20:
            return canonical[:4]
        return None
    if rule == "ndc_labeler":
        if "-" in canonical:
            return canonical.split("-", 1)[0]
        return canonical[:5] if len(canonical) >= 5 else None
    raise ValueError(f"unknown prefix rule: {rule}")


def canonicalise_key(rule: str, raw: str) -> str:
    s = raw.strip()
    if rule == "gb_postcode":
        compact = re.sub(r"[\s-]+", "", s.upper())
        if 5 <= len(compact) <= 7:
            return f"{compact[:-3]} {compact[-3:]}"
        return s.upper()
    if rule == "us_zip5":
        if "-" in s:
            left = s.split("-", 1)[0].strip()
            return left.zfill(5) if left.isdigit() and 1 <= len(left) <= 5 else left
        if s.isdigit() and 8 <= len(s) <= 9:
            return s.zfill(9)[:5]
        if s.isdigit() and 1 <= len(s) <= 5:
            return s.zfill(5)
        return s
    if rule == "au_postcode4":
        return s.zfill(4) if s.isdigit() and 1 <= len(s) <= 4 else s
    if rule == "fips_code":
        if s.isdigit():
            if 3 <= len(s) <= 5:
                return s.zfill(5)
            if 1 <= len(s) <= 2:
                return s.zfill(2)
        return s
    if rule == "fixed_width_4":
        return s.zfill(4) if s.isdigit() and 1 <= len(s) <= 4 else s
    if rule == "country_name_fold":
        # Dataset already stores accent-folded lowercase name_key.
        return s.lower()
    if rule == "plain_trim":
        return s
    return s.upper()


def read_distinct_keys(duckdb_bin: str, url: str, column: str, prefix_rule: str | None) -> set[str]:
    escaped_url = url.replace("'", "''")
    quoted_col = '"' + column.replace('"', '""') + '"'
    if prefix_rule == "gb_sector":
        expr = f"left(trim(CAST({quoted_col} AS VARCHAR)), length(trim(CAST({quoted_col} AS VARCHAR))) - 2)"
    elif prefix_rule == "lei_lou_mod97":
        expr = f"left(upper(trim(CAST({quoted_col} AS VARCHAR))), 4)"
    elif prefix_rule == "ndc_labeler":
        expr = f"split_part(trim(CAST({quoted_col} AS VARCHAR)), '-', 1)"
    else:
        expr = f"trim(CAST({quoted_col} AS VARCHAR))"
    sql = (
        "INSTALL httpfs; LOAD httpfs; "
        f"SELECT DISTINCT {expr} AS k FROM read_parquet('{escaped_url}') "
        f"WHERE {quoted_col} IS NOT NULL AND trim(CAST({quoted_col} AS VARCHAR)) <> '';"
    )
    rows = duck_json(duckdb_bin, sql)
    return {str(r["k"]) for r in rows if r.get("k") is not None}


def build_index(duckdb_bin: str, catalog_url: str) -> dict[str, Any]:
    escaped_cat = catalog_url.replace("'", "''")
    meta_sql = f"""
    INSTALL ducklake; LOAD ducklake; INSTALL httpfs; LOAD httpfs;
    ATTACH 'ducklake:{escaped_cat}' AS lake (READ_ONLY);
    SELECT
      d.table_name,
      d.descriptor::VARCHAR AS descriptor_json,
      (SELECT list({{
        column_name: f.column_name,
        ordinal: f.ordinal,
        type: f.type,
        finetype_label: f.finetype_label,
        description: f.description,
        constraints: f.constraints::VARCHAR,
        is_key: f.is_key
      }} ORDER BY f.ordinal)
       FROM lake.meta.fields f WHERE f.table_name = d.table_name) AS fields,
      (SELECT sum(df.record_count)
       FROM __ducklake_metadata_lake.ducklake_table t
       JOIN __ducklake_metadata_lake.ducklake_schema s ON s.schema_id = t.schema_id
       JOIN __ducklake_metadata_lake.ducklake_data_file df ON df.table_id = t.table_id
       WHERE t.end_snapshot IS NULL AND s.end_snapshot IS NULL AND df.end_snapshot IS NULL
         AND coalesce(s.schema_name || '.', '') || t.table_name = d.table_name) AS row_count
    FROM lake.meta.descriptors d
    ORDER BY d.table_name;
    """
    rows = duck_json(duckdb_bin, meta_sql)

    snap_sql = f"""
    INSTALL ducklake; LOAD ducklake; INSTALL httpfs; LOAD httpfs;
    ATTACH 'ducklake:{escaped_cat}' AS lake (READ_ONLY);
    SELECT snapshot_id, commit_extra_info
    FROM ducklake_snapshots('lake')
    ORDER BY snapshot_id DESC;
    """
    snapshots = duck_json(duckdb_bin, snap_sql)
    log_cache: dict[str, Any] = {}

    filters: dict[str, dict[str, Any]] = {}
    datasets: list[dict[str, Any]] = []

    for row in rows:
        table_name = row["table_name"]
        if table_name in EXCLUDED_TABLES:
            continue
        desc = json.loads(row["descriptor_json"])
        resources = desc.get("resources") or []
        if not resources or not isinstance(resources[0].get("path"), str):
            continue
        url = resources[0]["path"]
        dataset_id = table_name.replace(".", "/", 1)
        fields = row["fields"] or []
        key_fields = [f for f in fields if f.get("is_key")]
        if not key_fields:
            continue

        sha256, download_bytes = sha256_url_from_snapshots(table_name, url, snapshots, log_cache)
        lic = (desc.get("licenses") or [{}])[0]
        licence_spdx = str(lic.get("name") or "unknown")
        licence_title = str(lic.get("title") or licence_spdx)
        attribution = str(lic.get("x-attribution") or lic.get("title") or "")

        # Build ReferenceKey entries.
        ref_keys: list[dict[str, Any]] = []
        for kf in key_fields:
            col = kf["column_name"]
            constraints = json.loads(kf["constraints"]) if kf.get("constraints") else {}
            pattern = constraints.get("pattern")
            ft = kf.get("finetype_label") or ""
            finetype_labels = [ft] if ft else []
            if table_name in COUNTRY_TABLES and col == "iso_a3":
                finetype_labels = [
                    "geography.location.country_code_alpha3",
                    "geography.location.country_code",
                ]
            elif table_name == "naturalearth.country_names" and col == "name_key":
                finetype_labels = ["geography.location.country"]
            norm = NORMALISATION_OVERRIDES.get((table_name, col), "upper_trim")
            prefix_rule = PREFIX_FILTER_RULES.get((table_name, col))
            filter_id = SHARED_FILTER_IDS.get((table_name, col), f"{table_name.replace('.', '_')}__{col}")
            if filter_id not in filters:
                print(f"  indexing {table_name}.{col} -> {filter_id}...", file=sys.stderr, flush=True)
                raw_keys = read_distinct_keys(duckdb_bin, url, col, prefix_rule)
                if prefix_rule:
                    bloom = build_bloom(raw_keys)
                    filters[filter_id] = {
                        "kind": "prefix_bloom",
                        "prefix_rule": prefix_rule,
                        **bloom,
                    }
                else:
                    canon_keys = {canonicalise_key(norm, k) for k in raw_keys if k}
                    bloom = build_bloom(canon_keys)
                    filters[filter_id] = {
                        "kind": "exact_bloom",
                        **bloom,
                    }
            ref_keys.append(
                {
                    "column": col,
                    "data_type": kf.get("type") or "string",
                    "finetype_labels": finetype_labels,
                    "pattern": pattern,
                    "normalisation": norm,
                    "name_hints": NAME_HINTS.get((table_name, col), [col]),
                    "filter_id": filter_id,
                }
            )

        # Add iso_a2 as a second key on Natural Earth country tables.
        if table_name in COUNTRY_TABLES and any(f["column_name"] == "iso_a2" for f in fields):
            filter_id = f"{table_name.replace('.', '_')}__iso_a2"
            if filter_id not in filters:
                print(f"  indexing {table_name}.iso_a2 -> {filter_id}...", file=sys.stderr, flush=True)
                raw_a2 = read_distinct_keys(duckdb_bin, url, "iso_a2", None)
                canon_a2 = {k.strip().upper() for k in raw_a2 if re.fullmatch(r"[A-Za-z]{2}", k.strip())}
                bloom = build_bloom(canon_a2)
                filters[filter_id] = {
                    "kind": "exact_bloom",
                    **bloom,
                }
            ref_keys.append(
                {
                    "column": "iso_a2",
                    "data_type": "string",
                    "finetype_labels": ["geography.location.country_code"],
                    "pattern": "^[A-Z]{2}$",
                    "normalisation": "upper_trim",
                    "name_hints": ["iso_a2", "iso2", "country_code"],
                    "filter_id": filter_id,
                }
            )

        primary_cols = {k["column"] for k in ref_keys}
        enrichment_columns = [
            {
                "name": f["column_name"],
                "data_type": f.get("type") or "string",
            }
            for f in fields
            if f["column_name"] not in primary_cols
        ]
        has_geometry = any(
            f["column_name"] in ("geom", "geometry") or f.get("type") == "geojson"
            for f in fields
        )
        datasets.append(
            {
                "id": dataset_id,
                "table_name": table_name,
                "title": str(desc.get("title") or dataset_id),
                "description": str(desc.get("description") or ""),
                "homepage": str(desc.get("homepage") or f"https://meridian.online/datasets/{dataset_id}"),
                "url": url,
                "sha256": sha256,
                "download_bytes": download_bytes,
                "row_count": int(row.get("row_count") or 0),
                "licence_spdx": licence_spdx,
                "licence_title": licence_title,
                "attribution": attribution,
                "keys": ref_keys,
                "enrichment_columns": enrichment_columns,
                "has_geometry": has_geometry,
                "bundled": table_name in BUNDLED_TABLES,
            }
        )

    datasets.sort(key=lambda d: d["id"])
    return {
        "version": 1,
        "generated_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "catalog_url": catalog_url,
        "filters": dict(sorted(filters.items())),
        "datasets": datasets,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--catalog", default=CATALOG_URL, help="DuckLake catalog URL or path")
    parser.add_argument("--duckdb", default=None, help="Path to duckdb CLI binary")
    parser.add_argument(
        "--out",
        default="crates/brightfield-shell/assets/reference-index.json.gz",
        help="Output .json.gz path",
    )
    args = parser.parse_args()

    duckdb_bin = find_duckdb(args.duckdb)
    index = build_index(duckdb_bin, args.catalog)
    payload = json.dumps(index, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    compressed = gzip.compress(payload, compresslevel=9, mtime=0)
    if len(compressed) > MAX_INDEX_GZ_BYTES:
        raise SystemExit(
            f"error: index size {len(compressed)} bytes exceeds budget {MAX_INDEX_GZ_BYTES}"
        )
    out_path.write_bytes(compressed)
    print(
        f"wrote {out_path}: {len(index['datasets'])} datasets, {len(index['filters'])} filters, "
        f"{len(payload):,} raw bytes, {len(compressed):,} gzip bytes",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
