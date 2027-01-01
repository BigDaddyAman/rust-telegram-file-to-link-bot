pub mod access;
pub mod mode;

pub fn format_size(bytes: u64) -> String {
    use crate::config::MIB;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{:.2} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * MIB {
        format!("{:.2} MB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.2} GB", bytes as f64 / (1024 * MIB) as f64)
    }
}

#[test]
fn formats_size_at_unit_boundaries() {
    for (bytes, expected) in [
        (0, "0 B"),
        (246, "246 B"),
        (1023, "1023 B"),
        (1024, "1.00 KB"),
        (1536, "1.50 KB"),
        (1 << 20, "1.00 MB"),
        (1 << 30, "1.00 GB"),
        (4 << 30, "4.00 GB"),
    ] {
        assert_eq!(format_size(bytes), expected);
    }
}
