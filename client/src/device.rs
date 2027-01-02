//! What one computer tells the other about a device.

use std::fmt;

use serde::{Deserialize, Serialize};

const MAX_NAME: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Low,
    Full,
    High,
    Super,
}

impl Speed {
    /// The number of this speed in the USB/IP protocol.
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Full => 2,
            Self::High => 3,
            Self::Super => 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub name: Name,
    pub vendor: u16,
    pub product: u16,
    pub speed: Speed,
    /// The number of the device on the computer that lends it. USB/IP puts it in each request, and
    /// Linux refuses requests with another one.
    pub id: u32,
}

impl Device {
    /// People name a device by its name, or by its type as `VENDOR:PRODUCT`.
    #[must_use]
    pub fn is_called(&self, text: &str) -> bool {
        self.name.0.eq_ignore_ascii_case(text)
            || format!("{:04x}:{:04x}", self.vendor, self.product).eq_ignore_ascii_case(text)
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} ({:04x}:{:04x})", self.name, self.vendor, self.product)
    }
}

/// A name from another computer. It has no control characters, which could change a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
pub struct Name(String);

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for Name {
    fn from(text: String) -> Self {
        Self(text.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_change_the_terminal() {
        let json = r#"{"name":"\u001b[2JPhone\n","vendor":1452,"product":4776,"speed":"super","id":1}"#;
        let device: Device = serde_json::from_str(json).unwrap();
        assert_eq!(device.to_string(), "[2JPhone (05ac:12a8)");
    }
}
