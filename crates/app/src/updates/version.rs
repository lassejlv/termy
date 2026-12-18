//! Versions as Termy tags them, ordered by semver precedence.

use std::cmp::Ordering;

/// A version as Termy tags them: `1.2.3` and an optional prerelease (`-beta.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pub(super) pre: Vec<String>,
}

impl Version {
    /// `v1.2.3-beta.4+build`; a leading `v` and build metadata are ignored, missing parts are
    /// zero.
    pub fn parse(tag: &str) -> Option<Version> {
        let tag = tag.trim();
        let tag = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
        let tag = tag.split('+').next()?;
        let (core, pre) = match tag.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').map(str::to_owned).collect()),
            None => (tag, Vec::new()),
        };
        let mut parts = core.split('.');
        let mut next = || -> Option<u64> { parts.next().map_or(Some(0), |p| p.parse().ok()) };
        let core = [next()?, next()?, next()?];
        if parts.next().is_some() {
            return None;
        }
        Some(Version { core, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    /// Semver precedence: the numbers, then a release above its prereleases, which compare
    /// part by part (numbers numerically, below words).
    fn cmp(&self, other: &Version) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(a), Ok(b)) => a.cmp(&b),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::VERSION;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_order_as_semver() {
        assert!(v("v0.2.0") > v("0.1.9"));
        assert!(v("1.10.0") > v("1.9.3"));
        assert!(v("1.0.0") > v("1.0.0-beta.9"));
        assert!(v("1.0.0-beta.10") > v("1.0.0-beta.9"));
        assert!(v("1.0.0-beta") > v("1.0.0-alpha.3"));
        assert!(v("1.0.0-beta.1") > v("1.0.0-beta"));
        assert!(v("1.0.0-rc.1") > v("1.0.0-beta.2"));
        assert!(
            v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"),
            "words above numbers"
        );
        assert_eq!(v("v1.2"), v("1.2.0"));
        assert_eq!(v("1.2.3+build.7"), v("1.2.3"));
        assert_eq!(Version::parse("1.2.x"), None);
        assert_eq!(Version::parse("1.2.3.4"), None);
        assert_eq!(Version::parse("nightly"), None);
        assert!(Version::parse(VERSION).is_some());
    }

    #[test]
    fn the_rewrite_line_orders_above_the_old_app() {
        let line = [
            "1.0.0-rc.12",
            "1.0.0-rc.13",
            "1.5.0-alpha.1",
            "1.5.0-alpha.2",
            "1.5.0-alpha.10",
            "1.5.0-beta.1",
            "1.5.0-rc.1",
            "1.5.0",
            "1.5.1-alpha.1",
        ];
        for pair in line.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn prints_as_tagged_without_the_v() {
        assert_eq!(v("v1.5.0-alpha.2").to_string(), "1.5.0-alpha.2");
        assert_eq!(v("1.5.0").to_string(), "1.5.0");
        assert_eq!(v(VERSION).to_string(), VERSION);
    }
}
