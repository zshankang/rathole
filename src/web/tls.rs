//! TLS support for the web management UI, based on `native-tls`

use anyhow::{Context, Result};
use hyper::server::accept::Accept;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};
use tokio::net::{TcpListener, TcpStream};
use tokio_native_tls::{TlsAcceptor, TlsStream};

type Handshake = Pin<Box<dyn std::future::Future<Output = io::Result<TlsStream<TcpStream>>> + Send>>;

/// Accepts TCP connections and performs the TLS handshake on them
pub struct TlsAccept {
    listener: TcpListener,
    acceptor: TlsAcceptor,
    pending: Option<Handshake>,
}

impl TlsAccept {
    pub async fn bind(addr: SocketAddr, pkcs12: &Path, password: &str) -> Result<TlsAccept> {
        let bytes = tokio::fs::read(pkcs12)
            .await
            .with_context(|| format!("Failed to read the pkcs12 file {}", pkcs12.display()))?;

        let identity = native_tls::Identity::from_pkcs12(&bytes, password)
            .with_context(|| "Failed to load the pkcs12 file of the web management UI")?;
        let acceptor = native_tls::TlsAcceptor::new(identity)
            .with_context(|| "Failed to create the TLS acceptor")?;

        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("Failed to listen at {}", addr))?;

        Ok(TlsAccept {
            listener,
            acceptor: TlsAcceptor::from(acceptor),
            pending: None,
        })
    }
}

impl Accept for TlsAccept {
    type Conn = TlsStream<TcpStream>;
    type Error = io::Error;

    fn poll_accept(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<io::Result<Self::Conn>>> {
        let this = self.as_mut().get_mut();

        loop {
            let pending = this
                .pending
                .as_mut()
                .map(|pending| pending.as_mut().poll(cx));

            if let Some(pending) = pending {
                match pending {
                    Poll::Ready(res) => {
                        this.pending = None;
                        return Poll::Ready(Some(res));
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }

            match this.listener.poll_accept(cx) {
                Poll::Ready(Ok((stream, _))) => {
                    let acceptor = this.acceptor.clone();
                    this.pending = Some(Box::pin(async move {
                        acceptor
                            .accept(stream)
                            .await
                            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))
                    }));
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Some(Err(e))),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}
