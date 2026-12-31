//! A request for one loan. Its code goes to the person who has the device.

use std::{
    fmt,
    str::FromStr,
    time::{Duration, Instant},
};

use data_encoding::BASE32_DNSCURVE;
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

const ID_LEN: usize = 32;
const SECRET_LEN: usize = 16;

/// How long a request waits for a person to lend a device.
pub const VALID_FOR: Duration = Duration::from_hours(1);

#[derive(Clone, Serialize, Deserialize)]
pub struct Secret([u8; SECRET_LEN]);

impl Secret {
    #[must_use]
    pub fn random() -> Self {
        Self(rand::random())
    }
}

/// Names the computer that wants a device, and proves that it asked for one.
#[derive(Clone)]
pub struct Code {
    pub borrower: EndpointId,
    pub secret: Secret,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let bytes = [self.borrower.as_bytes().as_slice(), &self.secret.0].concat();
        f.write_str(&BASE32_DNSCURVE.encode(&bytes))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("This is not a complete code. Copy it again.")]
pub struct BadCode;

impl FromStr for Code {
    type Err = BadCode;

    fn from_str(text: &str) -> Result<Self, BadCode> {
        let bytes = BASE32_DNSCURVE.decode(text.trim().as_bytes()).map_err(|_| BadCode)?;
        let (id, secret) = bytes.split_first_chunk::<ID_LEN>().ok_or(BadCode)?;
        Ok(Self {
            borrower: EndpointId::from_bytes(id).map_err(|_| BadCode)?,
            secret: Secret(secret.try_into().map_err(|_| BadCode)?),
        })
    }
}

/// The request on the computer that made it. The first lender who knows the secret gets it, and
/// after that only the same computer can come back.
pub struct Request {
    secret: Secret,
    expires: Instant,
    lender: Option<EndpointId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Refusal {
    #[error("The other computer does not know this code.")]
    WrongSecret,
    #[error("The code is too old. Ask for a new one.")]
    Expired,
    #[error("Another computer already used this code. Ask for a new one.")]
    Used,
}

impl Request {
    #[must_use]
    pub fn new(secret: Secret, now: Instant) -> Self {
        Self { secret, expires: now + VALID_FOR, lender: None }
    }

    pub fn accept(&mut self, lender: EndpointId, secret: &Secret, now: Instant) -> Result<(), Refusal> {
        if !bool::from(self.secret.0.ct_eq(&secret.0)) {
            return Err(Refusal::WrongSecret);
        }
        match self.lender {
            Some(known) if known == lender => Ok(()),
            Some(_) => Err(Refusal::Used),
            None if now >= self.expires => Err(Refusal::Expired),
            None => {
                self.lender = Some(lender);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;

    use super::*;

    fn computer() -> EndpointId {
        SecretKey::generate().public()
    }

    #[test]
    fn a_code_survives_a_copy() {
        let code = Code { borrower: computer(), secret: Secret::random() };
        let text = code.to_string();
        let copy: Code = format!(" {text}\n").parse().unwrap();
        assert!(
            text.len() == 77 && text.chars().all(|c| c.is_ascii_alphanumeric()),
            "easy to select: {text}"
        );
        assert_eq!((copy.borrower, copy.secret.0), (code.borrower, code.secret.0));
        assert!(text[..60].parse::<Code>().is_err());
    }

    #[test]
    fn only_the_first_lender_can_use_a_request() {
        let (now, secret, first) = (Instant::now(), Secret::random(), computer());
        let mut request = Request::new(secret.clone(), now);
        assert_eq!(request.accept(computer(), &Secret::random(), now), Err(Refusal::WrongSecret));
        assert_eq!(request.accept(first, &secret, now), Ok(()));
        assert_eq!(request.accept(computer(), &secret, now), Err(Refusal::Used));
    }

    #[test]
    fn a_loan_can_last_longer_than_the_request() {
        let (now, secret, first) = (Instant::now(), Secret::random(), computer());
        let later = now + VALID_FOR;
        let mut used = Request::new(secret.clone(), now);
        used.accept(first, &secret, now).unwrap();
        assert_eq!(used.accept(first, &secret, later), Ok(()));
        let mut unused = Request::new(secret.clone(), now);
        assert_eq!(unused.accept(first, &secret, later), Err(Refusal::Expired));
    }
}
