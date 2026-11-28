//! A whole percentage of a count of connections, rounded down.
//!
//! A percentage of a pool names whole connections: rounded down, a part too
//! small to make one connection makes none.

/// `percent` of `connections`, rounded down to whole connections.
///
/// Computed without overflow for every `u32` count and every `percent` up to
/// 100.
#[must_use]
pub const fn percent_of(percent: u8, connections: u32) -> u32 {
    let percent = percent as u32;
    connections / 100 * percent + connections % 100 * percent / 100
}

#[cfg(test)]
mod tests {
    use crate::schema::database::connection_percentage::percent_of;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_percentage_names_whole_connections_rounded_down() {
        assert_eq!(percent_of(25, 32), 8);
        assert_eq!(percent_of(25, 3), 0);
        assert_eq!(percent_of(50, 3), 1);
        assert_eq!(percent_of(0, 32), 0);
    }

    #[test]
    fn the_whole_of_any_count_is_every_connection() {
        assert_eq!(percent_of(100, 7), 7);
        assert_eq!(percent_of(100, u32::MAX), u32::MAX);
        assert_eq!(percent_of(99, u32::MAX), 4_252_017_622);
    }
}
