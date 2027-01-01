//! A request that never got an answer, in words a person can act on (#1457).
//! reqwest's own text leaves out the cause, so "connection refused" and "no
//! network" both read "error sending request for url (…)".

/// The text for a transport failure: which server could not be reached and
/// what to do. Any other failure is `http error: ` and reqwest's words. Only
/// the host is named: a path or query can carry what should not be on screen.
pub(crate) fn explain(error: &reqwest::Error) -> String {
    unreached(error).unwrap_or_else(|| format!("http error: {error}"))
}

/// The same for the model lists, whose other failures keep reqwest's words
/// alone, as before.
pub(crate) fn explain_bare(error: &reqwest::Error) -> String {
    unreached(error).unwrap_or_else(|| error.to_string())
}

/// A refused or unmade connection names the server as unreachable. A request
/// that connected and then ran past its own time limit (a model list, a key
/// test) says the server was slow instead: a local model still loading is
/// running, not down.
fn unreached(error: &reqwest::Error) -> Option<String> {
    let url = error.url()?;
    if error.is_connect() {
        Some(unreachable_text(url))
    } else if error.is_timeout() {
        Some(slow_text(url))
    } else {
        None
    }
}

fn is_local(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn slow_text(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("the model provider");
    let local = is_local(host);
    match url.port() {
        Some(11434) if local => {
            "Ollama didn't answer in time. It may still be loading the model; Retry.".to_string()
        }
        Some(port) if local => {
            format!("The local server on port {port} didn't answer in time. Retry.")
        }
        _ => format!("{host} didn't answer in time. Retry."),
    }
}

fn unreachable_text(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("the model provider");
    let local = is_local(host);
    // 11434 is Ollama's port (`provider::OLLAMA_DEFAULT_BASE_URL`).
    match url.port() {
        Some(11434) if local => {
            "Ollama isn't running. Start it with `ollama serve`, then Retry.".to_string()
        }
        Some(port) if local => {
            format!("Couldn't reach the local server on port {port}. Start it, then Retry.")
        }
        _ => format!("Couldn't reach {host}. Check your internet connection, then Retry."),
    }
}

#[cfg(test)]
mod tests {
    use super::{slow_text, unreachable_text};

    fn text(url: &str) -> String {
        unreachable_text(&url::Url::parse(url).unwrap())
    }

    #[test]
    fn an_unreached_server_is_named_with_what_to_do() {
        assert_eq!(
            text("http://localhost:11434/v1/chat/completions"),
            "Ollama isn't running. Start it with `ollama serve`, then Retry."
        );
        assert_eq!(
            text("http://127.0.0.1:8080/v1/chat/completions"),
            "Couldn't reach the local server on port 8080. Start it, then Retry."
        );
        assert_eq!(
            text("https://api.anthropic.com/v1/messages"),
            "Couldn't reach api.anthropic.com. Check your internet connection, then Retry."
        );
    }

    /// A refused connection is the real failure, not only a URL: port 1 on
    /// this machine has no listener.
    #[tokio::test]
    async fn a_refused_connection_reads_in_words() {
        let error = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get("http://127.0.0.1:1/v1/models")
            .send()
            .await
            .unwrap_err();
        assert_eq!(
            crate::Error::Http(error).to_string(),
            "Couldn't reach the local server on port 1. Start it, then Retry."
        );
    }

    #[test]
    fn a_slow_server_is_not_called_unreachable() {
        assert_eq!(
            slow_text(&url::Url::parse("http://localhost:11434/api/tags").unwrap()),
            "Ollama didn't answer in time. It may still be loading the model; Retry."
        );
        assert_eq!(
            slow_text(&url::Url::parse("https://api.anthropic.com/v1/models").unwrap()),
            "api.anthropic.com didn't answer in time. Retry."
        );
    }

    /// A listener that takes the connection and never answers: the request
    /// connects, then runs past its own limit.
    #[tokio::test]
    async fn a_request_that_connects_and_times_out_reads_as_slow() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let error = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{port}/v1/models"))
            .timeout(std::time::Duration::from_millis(200))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_timeout() && !error.is_connect());
        assert_eq!(
            crate::Error::Http(error).to_string(),
            format!("The local server on port {port} didn't answer in time. Retry.")
        );
        drop(listener);
    }
}
