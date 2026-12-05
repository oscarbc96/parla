use ai::{AiError, Backend, ClientConfig, client, is_local_endpoint};

#[test]
fn local_hosts_are_local() {
    for e in [
        "http://localhost:11434",
        "http://127.0.0.1:1234/v1",
        "http://[::1]:8080/v1",
        "http://LOCALHOST:11434/",
    ] {
        assert!(is_local_endpoint(e), "{e}");
    }
}

#[test]
fn other_hosts_are_remote() {
    for e in [
        "https://llm.example.internal/v1",
        "http://192.168.1.20:11434",
        "http://localhost.example.com",
        "not a url",
        "",
    ] {
        assert!(!is_local_endpoint(e), "{e}");
    }
}

#[test]
fn an_endpoint_that_is_not_http_is_rejected() {
    for e in ["ftp://localhost", "localhost:11434", "", "file:///tmp/x"] {
        let cfg = ClientConfig::new(Backend::Ollama, e);
        assert!(matches!(client(cfg), Err(AiError::InvalidEndpoint)), "{e}");
    }
}

#[test]
fn defaults_are_local() {
    for b in [Backend::Ollama, Backend::OpenAiCompatible] {
        assert!(is_local_endpoint(b.default_endpoint()));
    }
    assert_eq!(Backend::Ollama.default_endpoint(), "http://localhost:11434");
}

#[test]
fn model_names_match_with_or_without_the_latest_tag() {
    let installed = vec![
        ai::Model {
            id: "llama3.1:latest".into(),
        },
        ai::Model {
            id: "nomic-embed-text:v1.5".into(),
        },
    ];
    assert!(ai::has_model(&installed, "llama3.1"));
    assert!(ai::has_model(&installed, "llama3.1:latest"));
    assert!(ai::has_model(&installed, "nomic-embed-text:v1.5"));
    assert!(!ai::has_model(&installed, "nomic-embed-text"));
    assert!(!ai::has_model(&installed, "mistral"));
}

#[test]
fn errors_never_carry_secrets_or_bodies() {
    let e = AiError::ModelNotInstalled {
        model: "llama3.1".into(),
    };
    assert_eq!(e.to_string(), "model not installed: llama3.1");
}

#[test]
fn a_key_belongs_to_the_endpoint_host_and_port() {
    assert_eq!(
        ai::key_host("http://localhost:8080/v1").as_deref(),
        Some("localhost:8080")
    );
    assert_eq!(
        ai::key_host("HTTPS://LLM.Example.Internal/v1/").as_deref(),
        Some("llm.example.internal:443")
    );
    assert_eq!(
        ai::key_host("http://llm.example.internal").as_deref(),
        Some("llm.example.internal:80")
    );
    assert_eq!(
        ai::key_host("http://[::1]:1234/v1").as_deref(),
        Some("[::1]:1234")
    );
    // Another port is another server: it never gets this key.
    assert_ne!(
        ai::key_host("http://localhost:8080/v1"),
        ai::key_host("http://localhost:1234/v1")
    );
    for e in ["", "not a url", "ftp://localhost", "file:///tmp/x"] {
        assert_eq!(ai::key_host(e), None, "{e}");
    }
}
