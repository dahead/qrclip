//! The TCP connection of one client.

use std::io::{self, IoSlice};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

use crate::admission::SocketPermit;
use crate::traffic::Volume;

/// Counts what arrives during a session and belongs to no complete message
/// yet. The session cannot see that itself: a message may come in any number
/// of frames, even empty ones, and shows only once it is complete.
#[derive(Default)]
pub struct ArrivalMeter(Mutex<Arrivals>);

#[derive(Default)]
enum Arrivals {
    /// Plain HTTP, which costs nothing.
    #[default]
    Requests,
    Session {
        unaccounted: Volume,
        most: Volume,
    },
}

impl ArrivalMeter {
    /// A poisoned mutex only results from a panic in another thread; the
    /// count stays usable, so it is used anyway.
    fn arrivals(&self) -> MutexGuard<'_, Arrivals> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts from now on, and fails the socket once more than `most` belongs
    /// to no complete message.
    pub fn start_session(&self, most: Volume) {
        *self.arrivals() = Arrivals::Session {
            unaccounted: Volume::default(),
            most,
        };
    }

    fn arrived(&self, volume: Volume) -> io::Result<()> {
        match &mut *self.arrivals() {
            Arrivals::Requests => Ok(()),
            Arrivals::Session { unaccounted, most } => {
                *unaccounted = unaccounted.plus(volume);
                if *unaccounted > *most {
                    return Err(io::Error::other("a message without end"));
                }
                Ok(())
            }
        }
    }

    /// A complete message explains this much of what arrived.
    pub fn account_for(&self, volume: Volume) {
        match &mut *self.arrivals() {
            Arrivals::Requests => {}
            Arrivals::Session { unaccounted, .. } => *unaccounted = unaccounted.without(volume),
        }
    }

    pub fn unaccounted(&self) -> Volume {
        match &*self.arrivals() {
            Arrivals::Requests => Volume::default(),
            Arrivals::Session { unaccounted, .. } => *unaccounted,
        }
    }
}

/// Keeps its place among the sockets of its client until it is closed,
/// however long the session lasts that it may become.
pub struct ClientSocket {
    stream: TcpStream,
    meter: Arc<ArrivalMeter>,
    _permit: SocketPermit,
}

impl ClientSocket {
    pub fn new(stream: TcpStream, meter: Arc<ArrivalMeter>, permit: SocketPermit) -> Self {
        Self {
            stream,
            meter,
            _permit: permit,
        }
    }
}

impl AsyncRead for ClientSocket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.stream).poll_read(cx, buf))?;
        let arrived = Volume::of_length(buf.filled().len() - before);
        Poll::Ready(self.meter.arrived(arrived))
    }
}

impl AsyncWrite for ClientSocket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: Volume = Volume::bytes(100);

    #[test]
    fn requests_are_not_counted() {
        let meter = ArrivalMeter::default();
        assert!(meter.arrived(Volume::mebibytes(100)).is_ok());
        meter.start_session(MOST);
        assert_eq!(meter.unaccounted(), Volume::default());
    }

    #[test]
    fn complete_messages_make_room_for_more() {
        let meter = ArrivalMeter::default();
        meter.start_session(MOST);
        for _ in 0..10 {
            assert!(meter.arrived(MOST).is_ok());
            meter.account_for(MOST);
        }
        assert_eq!(meter.unaccounted(), Volume::default());
    }

    #[test]
    fn too_much_without_a_complete_message_fails_the_socket() {
        let meter = ArrivalMeter::default();
        meter.start_session(MOST);
        assert!(meter.arrived(MOST).is_ok());
        assert!(meter.arrived(Volume::bytes(1)).is_err());
        assert_eq!(meter.unaccounted(), Volume::bytes(101));
    }
}
