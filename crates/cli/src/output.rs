use std::io::{self, Write};

/// Match encoding/json's HTML and JavaScript-safe string escaping.
pub fn json(out: &mut impl Write, value: &impl serde::Serialize) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    for c in text.chars() {
        match c {
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => write!(out, "\\u{:04x}", c as u32)?,
            _ => write!(out, "{c}")?,
        }
    }
    writeln!(out)
}

/// Go tabwriter counts Unicode scalar values and pads all but the last column.
pub fn table<const N: usize>(
    out: &mut impl Write,
    rows: &[[impl AsRef<str>; N]],
) -> io::Result<()> {
    let mut widths = [0; N];
    for row in rows {
        for (cell, w) in row.iter().zip(&mut widths).take(N - 1) {
            *w = (*w).max(cell.as_ref().chars().count() + 2);
        }
    }
    for row in rows {
        for (cell, w) in row.iter().zip(widths) {
            write!(out, "{:w$}", cell.as_ref())?;
        }
        writeln!(out)?;
    }
    Ok(())
}
