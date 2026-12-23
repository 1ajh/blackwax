//! Telling "Apple could not be reached" from every other failure.

use std::io::ErrorKind;

/// Whether `e` is a request that got no answer because of the connection: no route, no such host,
/// cut off or timed out. An answer, whatever its status, is not.
pub fn offline(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| match cause.downcast_ref::<ureq::Error>() {
        // What came was not what TLS or HTTP allow: something did answer.
        Some(ureq::Error::Io(io)) => !matches!(io.kind(), ErrorKind::InvalidData | ErrorKind::InvalidInput),
        Some(ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed) => true,
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};

    fn failed(e: ureq::Error) -> anyhow::Error {
        Err::<(), _>(e).context("webPlayback").context("preparing").unwrap_err()
    }

    #[test]
    fn a_request_without_an_answer_is_offline() {
        for kind in [ErrorKind::ConnectionAborted, ErrorKind::NetworkUnreachable, ErrorKind::ConnectionRefused, ErrorKind::UnexpectedEof] {
            assert!(offline(&failed(ureq::Error::Io(kind.into()))), "{kind:?}");
        }
        // WSAEACCES and WSAENETUNREACH, as Windows reports a firewall and an unplugged cable.
        for code in [10013, 10051] {
            assert!(offline(&failed(ureq::Error::Io(std::io::Error::from_raw_os_error(code)))), "{code}");
        }
        assert!(offline(&failed(ureq::Error::HostNotFound)));
        assert!(offline(&failed(ureq::Error::Timeout(ureq::Timeout::Global))));
        assert!(offline(&ureq::Error::ConnectionFailed.into()));
    }

    #[test]
    fn answers_and_other_failures_are_not() {
        assert!(!offline(&anyhow!("webPlayback HTTP 503: down")));
        assert!(!offline(&anyhow!("io: connection refused")), "only the error itself counts, not words like it");
        assert!(!offline(&failed(ureq::Error::Io(ErrorKind::InvalidData.into()))));
        assert!(!offline(&failed(ureq::Error::Other("Farfromthetree does not connect to x".into()))));
        assert!(!offline(&std::io::Error::from(ErrorKind::NotFound).into()), "a file, not a request");
    }
}
