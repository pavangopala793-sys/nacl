// NACL-53A: Zero-Copy Postgres Wire Protocol Parser & Transaction State Machine
use nom::{
    bytes::complete::take,
    number::complete::{be_u32, be_u8},
    sequence::tuple,
    IResult,
};

#[derive(Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Idle,
    InTransaction,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PgMessage<'a> {
    Query(&'a str),
    Other(u8, &'a [u8]),
}

/// Zero-copy parsing of Postgres Wire Protocol Message Header
pub fn parse_pg_message(input: &[u8]) -> IResult<&[u8], PgMessage<'_>> {
    let (input, (msg_type, length)) = tuple((be_u8, be_u32))(input)?;
    let payload_len = (length.saturating_sub(4)) as usize;

    let (input, payload) = take(payload_len)(input)?;

    if msg_type == b'Q' {
        // Query message: string ending in \0
        let query_bytes = if payload.last() == Some(&0) {
            payload.get(..payload.len().saturating_sub(1)).map_or(payload, |sub| sub)
        } else {
            payload
        };
        let query_str = std::str::from_utf8(query_bytes).unwrap_or("");
        Ok((input, PgMessage::Query(query_str)))
    } else {
        Ok((input, PgMessage::Other(msg_type, payload)))
    }
}

pub struct PgConnectionGate {
    pub state: ConnectionState,
}

impl PgConnectionGate {
    #[must_use]
    pub const fn new() -> Self {
        Self { state: ConnectionState::Idle }
    }

    /// Process incoming packet and update internal transaction state
    /// # Errors
    /// Returns an error if the nom parser fails
    pub fn process_packet(&mut self, packet: &[u8]) -> Result<(), String> {
        let (_, msg) = parse_pg_message(packet).map_err(|e| format!("nom parse error: {e:?}"))?;

        if let PgMessage::Query(query) = msg {
            let q_upper = query.trim().to_uppercase();
            if q_upper.starts_with("BEGIN") {
                self.state = ConnectionState::InTransaction;
            } else if q_upper.starts_with("COMMIT") || q_upper.starts_with("ROLLBACK") {
                self.state = ConnectionState::Idle;
            }
        }
        Ok(())
    }

    /// Returns true if it is safe to swap volumes for this connection
    #[must_use]
    pub fn is_safe_to_swap(&self) -> bool {
        self.state == ConnectionState::Idle
    }
}

impl Default for PgConnectionGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_query() -> Result<(), String> {
        let mut packet = vec![b'Q', 0, 0, 0, 10];
        packet.extend_from_slice(b"BEGIN\0");

        let _gate = PgConnectionGate::new();
        let (rem, msg) = parse_pg_message(&packet).map_err(|e| format!("{e:?}"))?;
        assert!(rem.is_empty());
        assert_eq!(msg, PgMessage::Query("BEGIN"));
        Ok(())
    }

    #[test]
    fn test_gate_state_machine() -> Result<(), String> {
        let mut gate = PgConnectionGate::new();
        assert!(gate.is_safe_to_swap());

        // Construct BEGIN packet
        let mut begin_packet = vec![b'Q', 0, 0, 0, 10];
        begin_packet.extend_from_slice(b"BEGIN\0");
        gate.process_packet(&begin_packet)?;

        assert!(!gate.is_safe_to_swap());

        // Construct COMMIT packet
        let mut commit_packet = vec![b'Q', 0, 0, 0, 11];
        commit_packet.extend_from_slice(b"COMMIT\0");
        gate.process_packet(&commit_packet)?;

        assert!(gate.is_safe_to_swap());
        Ok(())
    }
}
