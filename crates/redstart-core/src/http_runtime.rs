//! Shared `rustls` HTTP client, Tokio HTTP runtime, and cooperative cancellation token.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use reqwest::{Client, redirect};
use tokio::sync::Notify;

pub(crate) const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_millis(3500);

static HTTP_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("redstart-core HTTP tokio runtime")
});

/// Builds the `rustls` client config using the bundled Mozilla root store (`webpki-roots`).
pub(crate) fn bundled_roots_tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring provider supports default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

static SHARED_HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    crate::ensure_rustls_provider();
    Client::builder()
        .tls_backend_preconfigured(bundled_roots_tls_config())
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .redirect(redirect::Policy::none())
        .build()
        .expect("redstart-core reqwest client")
});

pub(crate) fn shared_http_client() -> &'static Client {
    &SHARED_HTTP_CLIENT
}

pub(crate) fn http_runtime_handle() -> tokio::runtime::Handle {
    HTTP_RUNTIME.handle().clone()
}

/// Cooperative cancellation handle for blocking `UniFFI` HTTP helpers.
///
/// Calling [`CoreCancelToken::cancel`] wakes any in-flight HTTP future immediately and drops the
/// underlying `reqwest` socket without waiting for the read timeout.
#[derive(Debug, Default, uniffi::Object)]
pub struct CoreCancelToken {
    cancelled: AtomicBool,
    notify: Notify,
}

#[uniffi::export]
impl CoreCancelToken {
    /// Creates a new uncancelled token.
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Signals cancellation, interrupting any in-flight request bound to this token.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// Returns `true` if [`CoreCancelToken::cancel`] has already been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl CoreCancelToken {
    pub(crate) async fn cancelled(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.cancelled.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

/// Executes an HTTP future on `HTTP_RUNTIME`, safely bouncing through a scoped OS thread if the
/// caller is already executing inside a Tokio runtime (such as `RedstartEventListener::on_event`
/// or `#[tokio::test]`).
pub(crate) fn block_on_http<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| {
            s.spawn(|| HTTP_RUNTIME.block_on(fut))
                .join()
                .expect("redstart-core HTTP scoped thread panicked")
        })
    } else {
        HTTP_RUNTIME.block_on(fut)
    }
}

/// Runs `fut` on `HTTP_RUNTIME`, aborting promptly with `None` if `cancel` is signalled.
pub(crate) fn block_on_http_cancellable<F, T>(
    cancel: Option<Arc<CoreCancelToken>>,
    fut: F,
) -> Option<T>
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    let Some(token) = cancel else {
        return Some(block_on_http(fut));
    };
    if token.is_cancelled() {
        return None;
    }
    block_on_http(async move {
        tokio::select! {
            biased;
            () = token.cancelled() => None,
            out = fut => Some(out),
        }
    })
}
