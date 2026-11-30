pub const NAV_DRAWER: f32 = 1000.0;

pub fn nav_is_drawer(viewport_width: f32) -> bool {
    viewport_width <= NAV_DRAWER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidebar_turns_into_a_drawer_at_a_thousand_pixels_and_below() {
        assert!(nav_is_drawer(1000.0));
        assert!(nav_is_drawer(960.0));
        assert!(!nav_is_drawer(1000.5));
    }
}
