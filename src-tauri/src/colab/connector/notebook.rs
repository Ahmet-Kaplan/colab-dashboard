//! Deterministic Colab notebook generator for the connector (CDX-4).
//!
//! The same connector source always produces the same notebook JSON and SHA-256 fingerprint.
//! The notebook embeds the connector source as base64, verifies its SHA-256 before writing it
//! and starts the FastAPI agent on Colab's proxy port.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const CONNECTOR_SOURCE: &str =
    include_str!("../../../../runtime/connector/connector_server.py");

#[derive(Debug, Clone, PartialEq)]
pub struct ConnectorNotebook {
    pub notebook: Value,
    pub sha256: String,
}

pub fn connector_source_sha256() -> String {
    let digest = Sha256::digest(CONNECTOR_SOURCE.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Builds a deterministic `nbformat` 4 notebook embedding `source`. The fingerprint is the
/// SHA-256 of the exact connector source bytes.
pub fn build_notebook_from_source(source: &str) -> ConnectorNotebook {
    let digest = Sha256::digest(source.as_bytes());
    let sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let source_b64 = STANDARD.encode(source.as_bytes());
    let install_cell = format!(
        "# Colab Dashboard connector\nimport base64, hashlib, os, pathlib\nCONNECTOR_SHA = \"{sha}\"\nsource = base64.b64decode(\"{source_b64}\").decode(\"utf-8\")\nassert hashlib.sha256(source.encode(\"utf-8\")).hexdigest() == CONNECTOR_SHA, \"connector source hash mismatch\"\npath = pathlib.Path(\"/content/colab_connector_server.py\")\npath.write_text(source, encoding=\"utf-8\")\nos.environ[\"CONNECTOR_SHA\"] = CONNECTOR_SHA\nprint(\"Connector source written:\", path, CONNECTOR_SHA)"
    );
    let start_cell = "!pip -q install fastapi uvicorn\nimport sys, threading, time, uvicorn\nsys.path.insert(0, \"/content\")\nimport colab_connector_server as connector\n\ntry:\n    from google.colab.output import eval_js\n    print(\"Runtime URL:\", eval_js(\"google.colab.kernel.proxyPort(8080)\"))\nexcept Exception:\n    print(\"Runtime URL: http://127.0.0.1:8080\")\n\nthreading.Thread(\n    target=lambda: uvicorn.run(connector.app, host=\"0.0.0.0\", port=8080, log_level=\"info\"),\n    daemon=True,\n).start()\nwhile True:\n    time.sleep(60)";
    let notebook = json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {
            "colab": { "provenance": [] },
            "colab_dashboard_connector_sha256": sha,
            "kernelspec": {
                "display_name": "Python 3",
                "language": "python",
                "name": "python3"
            },
            "language_info": { "name": "python" }
        },
        "cells": [
            {
                "cell_type": "markdown",
                "id": "connector-intro",
                "metadata": {},
                "source": [
                    "# Colab Dashboard Connector\n",
                    "\n",
                    "Run the cells below in Google Colab. The generated notebook embeds the connector\n",
                    "server source; the desktop verifies its Google ID token (JWKS signature, aud,\n",
                    "expiry, sub) before every request.\n",
                    "\n",
                    format!("connector_sha: {sha}\n")
                ]
            },
            {
                "cell_type": "code",
                "execution_count": null,
                "id": "connector-install",
                "metadata": {},
                "outputs": [],
                "source": vec![install_cell]
            },
            {
                "cell_type": "code",
                "execution_count": null,
                "id": "connector-start",
                "metadata": {},
                "outputs": [],
                "source": vec![start_cell.to_string()]
            }
        ]
    });
    ConnectorNotebook {
        notebook,
        sha256: sha,
    }
}

pub fn build_notebook() -> ConnectorNotebook {
    build_notebook_from_source(CONNECTOR_SOURCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notebook_generation_is_deterministic_and_changes_with_source() {
        let a = build_notebook();
        let b = build_notebook();
        assert_eq!(a.sha256, b.sha256);
        assert_eq!(a.notebook, b.notebook);
        assert_eq!(a.sha256, connector_source_sha256());
        assert_eq!(a.sha256.len(), 64);
        assert_eq!(a.notebook["metadata"]["colab_dashboard_connector_sha256"], a.sha256);
        let text = serde_json::to_string(&a.notebook).unwrap();
        assert!(text.contains(&a.sha256));
        assert!(text.contains("colab_connector_server.py"));

        let modified = build_notebook_from_source(&format!("{CONNECTOR_SOURCE}\n# changed\n"));
        assert_ne!(modified.sha256, a.sha256);
        assert_ne!(modified.notebook, a.notebook);
    }

    #[test]
    fn notebook_embeds_source_that_decodes_back_to_the_same_hash() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let nb = build_notebook();
        let cell = nb.notebook["cells"][1]["source"][0].as_str().unwrap();
        let start = cell.find("base64.b64decode(\"").unwrap() + "base64.b64decode(\"".len();
        let rest = &cell[start..];
        let end = rest.find('"').unwrap();
        let decoded = STANDARD.decode(&rest[..end]).unwrap();
        let digest = Sha256::digest(&decoded);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, nb.sha256);
        assert_eq!(decoded, CONNECTOR_SOURCE.as_bytes());
    }
}
