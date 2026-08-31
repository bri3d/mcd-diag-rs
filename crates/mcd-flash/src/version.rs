//! Specification versions carried by a session's Special Data Groups.

use std::fmt;
use std::str::FromStr;

use crate::error::FlashError;

/// A `major.minor.revision` specification version, ordered by component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpecVersion {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

impl SpecVersion {
    pub const fn new(major: u32, minor: u32, revision: u32) -> Self {
        Self {
            major,
            minor,
            revision,
        }
    }

    /// Default VW80126 version when a session declares no `SDGC_VW80126`.
    /// Selects the 3-byte ALFID array and the addressed checkMemory request.
    pub const V1_2_0: Self = Self::new(1, 2, 0);
    /// 2-byte ALFID array and the opaque checkMemory request. Also the default
    /// ECU-MEM spec version.
    pub const V2_0_0: Self = Self::new(2, 0, 0);
    /// ECU-MEM spec version at and above which an `ALFID` security is
    /// mandatory rather than optional.
    pub const V3_0_0: Self = Self::new(3, 0, 0);
}

impl fmt::Display for SpecVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.revision)
    }
}

impl FromStr for SpecVersion {
    type Err = FlashError;

    /// Parses `major[.minor[.revision]]`; absent components are zero.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let mut parts = s.split('.');
        let mut next = |what: &'static str| -> Result<u32, FlashError> {
            match parts.next() {
                None => Ok(0),
                Some(p) => p.trim().parse::<u32>().map_err(|_| FlashError::Version {
                    value: s.to_owned(),
                    what,
                }),
            }
        };
        let major = next("major")?;
        let minor = next("minor")?;
        let revision = next("revision")?;
        if parts.next().is_some() {
            return Err(FlashError::Version {
                value: s.to_owned(),
                what: "too many components",
            });
        }
        Ok(Self {
            major,
            minor,
            revision,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_orders() {
        assert_eq!("3.0.0".parse::<SpecVersion>().unwrap(), SpecVersion::V3_0_0);
        assert_eq!("2.0.0".parse::<SpecVersion>().unwrap(), SpecVersion::V2_0_0);
        assert!(SpecVersion::V1_2_0 < SpecVersion::V2_0_0);
        assert!(SpecVersion::V3_0_0 >= SpecVersion::V2_0_0);
    }

    #[test]
    fn short_forms_default_to_zero() {
        assert_eq!(
            "4".parse::<SpecVersion>().unwrap(),
            SpecVersion::new(4, 0, 0)
        );
        assert_eq!(
            "3.1".parse::<SpecVersion>().unwrap(),
            SpecVersion::new(3, 1, 0)
        );
    }

    #[test]
    fn rejects_nonsense() {
        assert!("".parse::<SpecVersion>().is_err());
        assert!("x.y".parse::<SpecVersion>().is_err());
        assert!("1.2.3.4".parse::<SpecVersion>().is_err());
    }
}
