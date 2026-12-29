//! What a client shows to be let into a room: that it holds the pairing, and
//! for the host, that it is the one who claimed the room.

use serde::Deserialize;

/// 32 bytes as base64url without padding.
const TOKEN_LEN: usize = 43;

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidToken;

/// A value only its owner knows. The server keeps it in memory to recognize
/// the owner again and never tells it to anyone.
#[derive(Clone, Debug)]
struct Token([u8; TOKEN_LEN]);

impl Token {
    fn parse(text: &str) -> Result<Self, InvalidToken> {
        let bytes: [u8; TOKEN_LEN] = text.as_bytes().try_into().map_err(|_| InvalidToken)?;
        bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            .then_some(Self(bytes))
            .ok_or(InvalidToken)
    }

    /// Takes the same time wherever the two differ, so response times do not
    /// tell a guesser how much of its guess was right.
    fn matches(&self, shown: &Self) -> bool {
        let difference = self
            .0
            .iter()
            .zip(shown.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        std::hint::black_box(difference) == 0
    }
}

/// Derived from the pairing key by a one-way hash: shows that a client holds
/// the key without telling the server the key. Knowing the session ID alone
/// (from a proxy log, say) opens no room.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct PairingProof(Token);

impl PairingProof {
    pub fn parse(text: &str) -> Result<Self, InvalidToken> {
        Token::parse(text).map(Self)
    }

    pub fn matches(&self, shown: &Self) -> bool {
        self.0.matches(&shown.0)
    }
}

impl TryFrom<String> for PairingProof {
    type Error = InvalidToken;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

/// Random value the host made up for itself. Every device of a pairing holds
/// the same key, so this is the only thing that tells the host from them.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct HostSecret(Token);

impl HostSecret {
    pub fn parse(text: &str) -> Result<Self, InvalidToken> {
        Token::parse(text).map(Self)
    }

    pub fn matches(&self, shown: &Self) -> bool {
        self.0.matches(&shown.0)
    }
}

impl TryFrom<String> for HostSecret {
    type Error = InvalidToken;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl std::fmt::Display for InvalidToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a 32-byte base64url token")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const B: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA-_";

    #[test]
    fn parses_only_tokens_of_the_right_shape() {
        assert!(PairingProof::parse(A).is_ok());
        assert!(HostSecret::parse(B).is_ok());
        assert_eq!(PairingProof::parse("short").err(), Some(InvalidToken));
        assert!(HostSecret::parse(&A.replace('A', "+")).is_err());
        assert!(HostSecret::parse(&format!("{A}A")).is_err());
    }

    #[test]
    fn matches_only_the_same_token() {
        let proof = PairingProof::parse(A).expect("valid");
        assert!(proof.matches(&PairingProof::parse(A).expect("valid")));
        assert!(!proof.matches(&PairingProof::parse(B).expect("valid")));
        let secret = HostSecret::parse(B).expect("valid");
        assert!(secret.matches(&HostSecret::parse(B).expect("valid")));
        assert!(!secret.matches(&HostSecret::parse(A).expect("valid")));
    }

    #[test]
    fn reads_from_json() {
        let proof: PairingProof = serde_json::from_str(&format!("\"{A}\"")).expect("valid");
        assert!(proof.matches(&PairingProof::parse(A).expect("valid")));
        assert!(serde_json::from_str::<HostSecret>("\"x\"").is_err());
    }
}
