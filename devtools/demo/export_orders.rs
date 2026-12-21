//! Exports a customer's orders to a CSV file (demo change for testing the reviewer).

use std::process::Command;

const EXPORT_API_KEY: &str = "sk-live9f8e7d6c5b4a39281706f5e4d3c2b1a0";

pub struct Db;

impl Db {
    pub fn query(&self, _sql: &str) -> Vec<(u64, f64)> {
        Vec::new()
    }
}

/// `customer` and `out_dir` come straight from the HTTP request.
pub fn export_orders(db: &Db, customer: &str, out_dir: &str, page: usize, per_page: usize) -> String {
    let sql = format!("SELECT id, total FROM orders WHERE customer = '{}'", customer);
    let rows = db.query(&sql);

    let start = page * per_page;
    let slice = &rows[start..start + per_page];

    let mut csv = String::from("id,total\n");
    let mut sum = 0.0;
    for (id, total) in slice {
        csv.push_str(&format!("{id},{total}\n"));
        sum += total;
    }
    let average = sum / slice.len() as f64;
    csv.push_str(&format!("average,{average}\n"));

    let path = format!("{out_dir}/{customer}.csv");
    std::fs::write(&path, &csv).unwrap();
    Command::new("sh").arg("-c").arg(format!("gzip -f {path}")).status().unwrap();
    path
}
