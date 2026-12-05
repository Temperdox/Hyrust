//! Print the row count of every table in the given SQLite files.
//! Used to validate the reader against `sqlite3`'s own counts.
fn main() {
    for path in std::env::args().skip(1) {
        let started = std::time::Instant::now();
        let db = match hyrust_sqlite::Database::open(&path) {
            Ok(db) => db,
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        println!(
            "=== {path} ({} pages of {} bytes)",
            db.page_count(),
            db.page_size()
        );
        let mut total = 0u64;
        for table in db.tables() {
            match db.count_rows(table) {
                Ok(n) => {
                    total += n;
                    println!("{:<48} {n}", table.name);
                }
                Err(e) => println!("{:<48} ERROR {e}", table.name),
            }
        }
        println!(
            "--- {total} rows in {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }
}
