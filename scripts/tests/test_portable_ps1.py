"""Static checks for the portable Windows packaging (CDX-7).

The actual single-file EXE build needs Windows (csc.exe, expand.exe, cargo for
windows) and the 437 MB WebView2 fixed-version CAB, so these tests validate the
manifest, PowerShell/C# contracts and that build-portable.ps1 aborts on a
SHA-256 mismatch before building anything.
"""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parent.parent.parent
BUILD = REPO / "scripts" / "build-portable.ps1"
VERIFY = REPO / "scripts" / "verify-portable.ps1"
LAUNCHER = REPO / "packaging" / "windows" / "PortableLauncher.cs"
MANIFEST = REPO / "packaging" / "webview2-runtime.json"


def test_manifest_has_version_url_and_sha256() -> None:
    data = json.loads(MANIFEST.read_text())
    assert data["version"] and isinstance(data["version"], str)
    assert data["url"].startswith("https://")
    assert len(data["sha256"]) == 64
    int(data["sha256"], 16)
    assert data["architecture"] == "x64"
    assert data["size"] > 100 * 1024 * 1024


def test_build_script_requires_custom_protocol_and_hash_verification() -> None:
    text = BUILD.read_text()
    assert "--features custom-protocol" in text
    assert "Get-FileHash -Algorithm SHA256" in text
    assert "SHA-256 mismatch" in text
    assert "PortableLauncher.cs" in text
    assert "PortableLauncher" in text or "portable-launcher.exe" in text
    assert "COLABPORTABLEV1!" in LAUNCHER.read_text()
    assert "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER" in LAUNCHER.read_text()
    assert "msedgewebview2.exe" in LAUNCHER.read_text()
    assert "webview2.lock" in LAUNCHER.read_text()
    assert "WebView2" in text or "webview2-runtime.json" in text


def test_verify_script_checks_cache_reuse_and_hidden_launch() -> None:
    text = VERIFY.read_text()
    assert "--portable-preflight" in text
    assert 'cache=hit' in text and 'cache=miss' in text
    assert "LASTWRITETIME" in text.upper() or "LastWriteTimeUtc" in text
    assert "-WindowStyle Hidden" in text
    assert "LOCALAPPDATA" in text and "APPDATA" in text


@pytest.mark.skipif(not shutil.which("pwsh"), reason="PowerShell not installed")
@pytest.mark.parametrize("script", [BUILD, VERIFY])
def test_powershell_scripts_parse(script: Path) -> None:
    cmd = (
        "$t=$null;$e=$null;"
        f"[System.Management.Automation.Language.Parser]::ParseFile('{script}',[ref]$t,[ref]$e)|Out-Null;"
        "if($e.Count -gt 0){$e|ForEach-Object{Write-Host $_.Message};exit 1}"
    )
    result = subprocess.run(["pwsh", "-NoProfile", "-Command", cmd], capture_output=True, text=True)
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.skipif(not shutil.which("pwsh"), reason="PowerShell not installed")
def test_mismatched_runtime_sha256_stops_build(tmp_path: Path) -> None:
    manifest = tmp_path / "manifest.json"
    manifest.write_text(
        json.dumps(
            {
                "version": "1.2.3.4",
                "architecture": "x64",
                "url": "https://example.invalid/webview2.cab",
                "sha256": "0" * 64,
                "size": 1,
            }
        )
    )
    cab = tmp_path / "runtime.cab"
    cab.write_bytes(b"not the real WebView2 runtime")
    out = tmp_path / "portable.exe"
    result = subprocess.run(
        [
            "pwsh",
            "-NoProfile",
            "-File",
            str(BUILD),
            "-RuntimeCab",
            str(cab),
            "-ManifestPath",
            str(manifest),
            "-OutputPath",
            str(out),
            "-SkipFrontendBuild",
        ],
        cwd=REPO,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0, result.stdout + result.stderr
    assert "SHA-256 mismatch" in (result.stdout + result.stderr)
    assert not out.exists()
