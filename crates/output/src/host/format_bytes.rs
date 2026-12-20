const KIB: u64 = 1024;
const MIB: u64 = KIB * 1024;
const GIB: u64 = MIB * 1024;

/// Format a terminal byte count with whole KiB and one decimal for larger units.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= GIB {
        return format!("{:.1} GiB", scaled(bytes, GIB));
    }
    format_up_to_mib(bytes, 0)
}

/// Entry weights keep one decimal for KiB and use MiB as the largest unit.
#[must_use]
pub fn format_entry_weight_bytes(bytes: u64) -> String {
    format_up_to_mib(bytes, 1)
}

fn format_up_to_mib(bytes: u64, kib_decimals: usize) -> String {
    if bytes >= MIB {
        format!("{:.1} MiB", scaled(bytes, MIB))
    } else if bytes >= KIB {
        format!("{:.kib_decimals$} KiB", scaled(bytes, KIB))
    } else {
        format!("{bytes} B")
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "terminal sizes use at most one decimal"
)]
fn scaled(bytes: u64, unit: u64) -> f64 {
    bytes as f64 / unit as f64
}
