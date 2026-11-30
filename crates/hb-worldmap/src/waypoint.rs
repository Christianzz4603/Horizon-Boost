//! Named places on the map.
//!
//! A set serializes to a small line-based text format (one waypoint per
//! line, tab-separated) so it fits a mod's key/value storage or a plain
//! file, and a damaged line costs only that waypoint.

/// Most waypoints one set holds.
pub const MAX_WAYPOINTS: usize = 256;
/// Longest name, in characters.
pub const MAX_NAME_CHARS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waypoint {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    /// `minecraft:overworld`, ...
    pub dimension: String,
    /// 0xRRGGBB.
    pub color: u32,
    pub visible: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WaypointError {
    EmptyName,
    NameTooLong,
    /// Control characters (tab, newline, ...) cannot be stored.
    BadCharacter,
    BadDimension,
    SetFull,
    NoSuchWaypoint,
}

impl std::fmt::Display for WaypointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WaypointError::EmptyName => "waypoint name is empty",
            WaypointError::NameTooLong => "waypoint name is too long",
            WaypointError::BadCharacter => "waypoint name has a control character",
            WaypointError::BadDimension => "waypoint dimension is not valid",
            WaypointError::SetFull => "too many waypoints",
            WaypointError::NoSuchWaypoint => "no such waypoint",
        })
    }
}

impl std::error::Error for WaypointError {}

impl Waypoint {
    pub fn validate(&self) -> Result<(), WaypointError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(WaypointError::EmptyName);
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(WaypointError::NameTooLong);
        }
        if self.name.chars().any(char::is_control) {
            return Err(WaypointError::BadCharacter);
        }
        if self.dimension.is_empty()
            || self
                .dimension
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(WaypointError::BadDimension);
        }
        Ok(())
    }

    /// Horizontal distance in blocks to a point.
    pub fn distance_to(&self, x: f64, z: f64) -> f64 {
        (f64::from(self.x) - x).hypot(f64::from(self.z) - z)
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct WaypointSet {
    items: Vec<Waypoint>,
}

impl WaypointSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Waypoint> {
        self.items.get(index)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Waypoint> {
        self.items.iter()
    }

    /// Adds a waypoint, returning its index.
    pub fn add(&mut self, mut wp: Waypoint) -> Result<usize, WaypointError> {
        wp.name = wp.name.trim().to_string();
        wp.validate()?;
        if self.items.len() >= MAX_WAYPOINTS {
            return Err(WaypointError::SetFull);
        }
        self.items.push(wp);
        Ok(self.items.len() - 1)
    }

    pub fn remove(&mut self, index: usize) -> Result<Waypoint, WaypointError> {
        if index < self.items.len() {
            Ok(self.items.remove(index))
        } else {
            Err(WaypointError::NoSuchWaypoint)
        }
    }

    pub fn rename(&mut self, index: usize, name: &str) -> Result<(), WaypointError> {
        let mut probe = self
            .items
            .get(index)
            .ok_or(WaypointError::NoSuchWaypoint)?
            .clone();
        probe.name = name.trim().to_string();
        probe.validate()?;
        self.items[index] = probe;
        Ok(())
    }

    pub fn set_visible(&mut self, index: usize, visible: bool) -> Result<(), WaypointError> {
        self.items
            .get_mut(index)
            .ok_or(WaypointError::NoSuchWaypoint)?
            .visible = visible;
        Ok(())
    }

    /// Visible waypoints of a dimension.
    pub fn visible_in<'a>(&'a self, dimension: &'a str) -> impl Iterator<Item = &'a Waypoint> {
        self.items
            .iter()
            .filter(move |w| w.visible && w.dimension == dimension)
    }

    /// The nearest visible waypoint of a dimension and its distance.
    pub fn nearest<'a>(
        &'a self,
        dimension: &'a str,
        x: f64,
        z: f64,
    ) -> Option<(&'a Waypoint, f64)> {
        self.visible_in(dimension)
            .map(|w| (w, w.distance_to(x, z)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// One tab-separated line per waypoint:
    /// `name, x, y, z, dimension, colour hex, 1|0 visible`.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for w in &self.items {
            s.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{:06x}\t{}\n",
                w.name,
                w.x,
                w.y,
                w.z,
                w.dimension,
                w.color & 0xff_ffff,
                u8::from(w.visible)
            ));
        }
        s
    }

    /// Parses text from [`to_text`](Self::to_text). Lines that do not parse
    /// or validate are skipped; the count of skipped lines is returned with
    /// the set.
    pub fn from_text(text: &str) -> (Self, usize) {
        let mut set = Self::new();
        let mut skipped = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match parse_line(line).and_then(|w| set.add(w).ok()) {
                Some(_) => {}
                None => skipped += 1,
            }
        }
        (set, skipped)
    }
}

fn parse_line(line: &str) -> Option<Waypoint> {
    let mut f = line.split('\t');
    let w = Waypoint {
        name: f.next()?.to_string(),
        x: f.next()?.parse().ok()?,
        y: f.next()?.parse().ok()?,
        z: f.next()?.parse().ok()?,
        dimension: f.next()?.to_string(),
        color: u32::from_str_radix(f.next()?, 16)
            .ok()
            .filter(|c| *c <= 0xff_ffff)?,
        visible: match f.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        },
    };
    f.next().is_none().then_some(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wp(name: &str, x: i32, z: i32, dim: &str) -> Waypoint {
        Waypoint {
            name: name.into(),
            x,
            y: 64,
            z,
            dimension: dim.into(),
            color: 0xff8800,
            visible: true,
        }
    }

    #[test]
    fn names_are_validated() {
        let mut s = WaypointSet::new();
        assert_eq!(
            s.add(wp("  ", 0, 0, "minecraft:overworld")),
            Err(WaypointError::EmptyName)
        );
        assert_eq!(
            s.add(wp(&"n".repeat(33), 0, 0, "d")),
            Err(WaypointError::NameTooLong)
        );
        assert_eq!(
            s.add(wp("a\tb", 0, 0, "d")),
            Err(WaypointError::BadCharacter)
        );
        assert_eq!(
            s.add(wp("a\nb", 0, 0, "d")),
            Err(WaypointError::BadCharacter)
        );
        assert_eq!(
            s.add(wp("ok", 0, 0, "bad dim")),
            Err(WaypointError::BadDimension)
        );
        assert_eq!(s.add(wp(&"é".repeat(32), 0, 0, "d")), Ok(0));
        assert_eq!(s.len(), 1, "only the 32-character name was accepted");
    }

    #[test]
    fn the_set_is_capped() {
        let mut s = WaypointSet::new();
        for i in 0..MAX_WAYPOINTS {
            s.add(wp(&format!("w{i}"), i as i32, 0, "d")).unwrap();
        }
        assert_eq!(
            s.add(wp("one more", 0, 0, "d")),
            Err(WaypointError::SetFull)
        );
    }

    #[test]
    fn nearest_only_considers_visible_waypoints_of_the_dimension() {
        let mut s = WaypointSet::new();
        s.add(wp("home", 0, 0, "ow")).unwrap();
        s.add(wp("mine", 100, 0, "ow")).unwrap();
        s.add(wp("portal", 5, 5, "nether")).unwrap();
        let (w, d) = s.nearest("ow", 90.0, 0.0).unwrap();
        assert_eq!((w.name.as_str(), d), ("mine", 10.0));
        s.set_visible(1, false).unwrap();
        assert_eq!(s.nearest("ow", 90.0, 0.0).unwrap().0.name, "home");
        assert!(s.nearest("end", 0.0, 0.0).is_none());
        assert_eq!(s.set_visible(9, true), Err(WaypointError::NoSuchWaypoint));
    }

    #[test]
    fn rename_and_remove() {
        let mut s = WaypointSet::new();
        s.add(wp("a", 0, 0, "d")).unwrap();
        s.rename(0, "  base ").unwrap();
        assert_eq!(s.get(0).unwrap().name, "base");
        assert_eq!(s.rename(0, ""), Err(WaypointError::EmptyName));
        assert_eq!(s.get(0).unwrap().name, "base");
        assert_eq!(s.rename(3, "x"), Err(WaypointError::NoSuchWaypoint));
        assert_eq!(s.remove(0).unwrap().name, "base");
        assert_eq!(s.remove(0), Err(WaypointError::NoSuchWaypoint));
    }

    #[test]
    fn text_round_trips_and_skips_damaged_lines() {
        let mut s = WaypointSet::new();
        s.add(wp("Home", -120, 45, "minecraft:overworld")).unwrap();
        let mut hidden = wp("Fortress", 300, -8, "minecraft:the_nether");
        hidden.visible = false;
        hidden.color = 0x00ff00;
        s.add(hidden).unwrap();
        let text = s.to_text();
        let (back, skipped) = WaypointSet::from_text(&text);
        assert_eq!((back, skipped), (s, 0));

        let damaged = format!(
            "{text}broken line\nx\t1\t2\n\nname\t1\t2\t3\td\tzzzzzz\t1\nname\t1\t2\t3\td\t1000000\t1\nn\t1\t2\t3\td\t00ff00\t2\nn\t1\t2\t3\td\t00ff00\t1\textra\n"
        );
        let (kept, skipped) = WaypointSet::from_text(&damaged);
        assert_eq!(kept.len(), 2);
        assert_eq!(skipped, 6);
    }
}
