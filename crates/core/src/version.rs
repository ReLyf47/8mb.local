/// Four-part application version embedded from the repository root `VERSION` file.
pub const FULL_VERSION_RAW: &str = include_str!("../../../VERSION");

pub fn full_version() -> &'static str {
    FULL_VERSION_RAW.trim()
}

pub fn display_version() -> String {
    let full = full_version();
    let mut parts = full.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(c)) => format!("{a}.{b}.{c}"),
        _ => full.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_parts() {
        let full = full_version();
        assert_eq!(full.split('.').count(), 4);
        assert_eq!(display_version().split('.').count(), 3);
    }
}
