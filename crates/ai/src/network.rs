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

fn unreached(error: &reqwest::Error) -> Option<String> {
    let url = error.url()?;
    (error.is_connect() || error.is_timeout()).then(|| unreachable_text(url))
}

fn unreachable_text(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("the model provider");
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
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
    use super::unreachable_text;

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
}
