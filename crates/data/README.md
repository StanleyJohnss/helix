# Data Studio

The service reads table windows on demand. Opening a table records its path in Recent and leaves the editor's versions alone. A data query runs locally. Only the explicit Ask action adds a selected excerpt to a message.

## File readers

- CSV and TSV use a streaming index of record boundaries. The reader detects the delimiter and header, handles quoted newlines, and keeps malformed lines visible with a warning. Override the header choice when the first row could be either labels or data. Empty unquoted cells are null. Quoted empty strings stay empty. The reader honors a UTF-16 byte order mark before guessing the encoding and transcodes UTF-16 into an unnamed temporary file.
- JSONL and NDJSON use the union of keys across records. A period separates nested keys. A literal period in a key is escaped as `\.`. Arrays stay together. Invalid JSON stays in the **Unparsed line** column.
- Logs accept line-delimited JSON, timestamped messages and `key=value` fields. Plain log lines keep their original text.
- Parquet uses the Apache Rust reader with Snappy, gzip and Zstandard enabled. Scans fetch just the columns needed by each query. The reader skips whole pages where offset indexes are available.
- SQLite opens the selected file read-only. An index of row IDs allows deep seeks without keeping a read transaction open between requests. Views and tables without an accessible row ID use a temporary result file. When a database uses write-ahead logging and its sidecars are missing, the reader uses a private temporary copy so SQLite cannot create files beside the original. Any surviving write-ahead log accompanies the copy.

## Requests

Send `document.data` over the [local protocol](../../docs/ipc.md#documents). Pass the absolute path and a fresh request ID. For example, to see the 128 highest amounts for Berlin in a four-column file, send the following arguments.

```json
{
  "path": "/tmp/orders.csv",
  "request": "orders-page-1",
  "offset": 0,
  "limit": 128,
  "filters": [{"column": 1, "value": "Berlin"}],
  "sort": [{"column": 2, "descending": true}, {"column": 0}],
  "profile": 2
}
```

Columns and offsets start at zero. Combine `filter` (a case-insensitive substring in any cell) with `filters` (all requested columns must match). Omit `sort` to retain source order. Use `header: true` or `header: false` to override detection for delimited files. For SQLite, pass a name in `table` to switch tables or views.

The reply includes `columns`, `types`, `tables`, `table`, `total`, `offset`, `rows` (strings or null), `warnings` and `revision`. A `preview: true` request can return a first screen while the total and schema are still provisional. When `partial` is true, request the complete index without that flag. Discard earlier windows if the revision changes.

A `profile` or list of `profiles` returns distinct and null counts, the five most frequent values and, for numbers and ISO dates, extrema, median and twelve histogram bins. Divide `nulls` by `total` to obtain the null fraction of the visible result. A zero `limit` requests metadata without sending any cells.

For `sql`, enter one read-only SELECT. Use the original table names for SQLite. Other formats expose a lazy virtual table named `data`, for example `SELECT city, SUM(amount) FROM data GROUP BY city`. The SQLite authorizer denies writes, attachment and changes to settings. A progress handler interrupts cancelled statements and enforces a 30-second SQL timeout. SQL results use an unnamed file so later pages see the same rows and the original database can release its locks. Set `refresh: true` on an explicit rerun.

File identity, modification and change timestamps, size and SQLite WAL state determine cache validity. The engine budgets 96 MiB for retained metadata and indexes. Individual indexes above 16 MiB spill to temporary storage. Actual working memory also includes the current records, decoded pages, parser buffers and SQLite's query workspace. Send `document.data_cancel` with the request ID to stop a scan and `document.data_close` with the path to release its cache. The service also evicts idle entries.

## Reproduce the checks

Run from the repository root. Generate the files separately so the generator's allocations stay out of peak RSS.

```sh
cargo test --release --locked -p helix-data
HELIX_FUZZ_SEEDS=10000 scripts/fuzz.sh data
cargo test --release --locked -p helix --all-features --bin helix-service documents::data::
cargo build --release --locked -p helix --example data_windows
files=$(mktemp -d)
cargo run --release --locked -p helix-data --example rows -- "$files"
measure="${CARGO_TARGET_DIR:-target}/release/examples/data_windows"
for mode in editor data queries; do
  /usr/bin/time -l "$measure" "$mode" "$files/500k.csv" 500000
  /usr/bin/time -l "$measure" "$mode" "$files/1m.csv" 1000000
done
/usr/bin/time -l "$measure" queries "$files/100k.parquet" 100000
/usr/bin/time -l "$measure" queries "$files/damaged.csv" 1000000
```

The `editor` and `data` modes read the same four-column CSV, check the first 128 rows and sample 101 deterministic windows across the file. They time the Rust readers through construction of the JSON value, excluding version storage, transport, WebKit and painting. `first_ms` measures the first window. In Data Studio, `indexed_ms` also includes completing the index after that preview.

The `queries` mode checks a case-insensitive search, a two-column sort of those results, a numeric profile and a SQL sum. Run it separately when comparing peak memory. Use the `maximum resident set size` line from macOS `time -l`, in bytes. The damaged CSV contains an unmatched quote halfway through. All one million rows should remain accessible.
