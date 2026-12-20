#!/usr/bin/env python3
"""Submit a published stable release's Windows installers to the Microsoft Store.

  payload VERSION SHA256SUMS
      Validate VERSION and SHA256SUMS and print the Microsoft Store Win32
      (MSI/EXE) UpdatePackagesRequest JSON payload.
  submit VERSION SHA256SUMS
      With MSSTORE_TENANT_ID, MSSTORE_CLIENT_ID, MSSTORE_CLIENT_SECRET,
      MSSTORE_SELLER_ID and MSSTORE_PRODUCT_ID set (from the protected msstore
      environment): authenticate via Microsoft Entra ID, replace the draft
      submission's Win32 EXE packages with the published signed -setup.exe URLs,
      commit the packages, wait until Store ingestion reports ready, and submit
      for certification. Warns and does nothing while the Store environment is
      not configured yet (scripts/release/README.md).

Uses the official Microsoft Store submission API for MSI/EXE apps
(https://api.store.microsoft.com/submission/v1). Pure standard library.
"""
import argparse
import json
import os
from pathlib import Path
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

RELEASES = "https://github.com/sheprd-labs/sheprd/releases"
STORE_API = "https://api.store.microsoft.com"
STORE_SCOPE = "https://api.store.microsoft.com/.default"
LOGIN_BASE = "https://login.microsoftonline.com"
# Microsoft Store submission API architecture names for each release target;
# Arm64 is listed whenever its installer is part of the release.
ARCHITECTURES = {"x86_64-pc-windows-msvc": "X64", "aarch64-pc-windows-msvc": "Arm64"}
REQUIRED = "x86_64-pc-windows-msvc"
LANGUAGES = ["en-us"]
INSTALLER_PARAMETERS = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART"
PACKAGE_TYPE = "exe"
CONFIG_VARS = (
    "MSSTORE_TENANT_ID",
    "MSSTORE_CLIENT_ID",
    "MSSTORE_CLIENT_SECRET",
    "MSSTORE_SELLER_ID",
    "MSSTORE_PRODUCT_ID",
)
UUID_RE = re.compile(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
PRODUCT_ID_RE = re.compile(r"^[A-Za-z0-9]{8,32}$")
SELLER_ID_RE = re.compile(r"^[0-9]{1,20}$")
POLL_INTERVAL_SECONDS = 10
POLL_TIMEOUT_SECONDS = 300


def check_version(version):
    if not re.fullmatch(r"[1-9][0-9]{7}\.[1-9][0-9]*", version):
        raise ValueError("Version must be YYYYMMDD.COUNTER (no v prefix, counter from 1, no leading zeros)")


def installers(version, sums):
    """{Store architecture: (installer URL, SHA-256)} for the setup.exe assets
    SHA256SUMS lists, which the publish job verified against the release."""
    check_version(version)
    digests = {}
    for line in sums.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._-]+)", line)
        if not match:
            raise ValueError("Malformed checksum entry")
        digests[match[2]] = match[1]
    found = {}
    for target, architecture in ARCHITECTURES.items():
        name = f"Sheprd-{version}-{target}-setup.exe"
        if name in digests:
            found[architecture] = (f"{RELEASES}/download/v{version}/{name}", digests[name])
        elif target == REQUIRED:
            raise ValueError(f"SHA256SUMS lists no {name}")
    return found


def build_payload(version, sums):
    """Build and verify the UpdatePackagesRequest body for the release."""
    expected = installers(version, sums)
    packages = []
    for architecture in ("X64", "Arm64"):
        if architecture not in expected:
            continue
        url, _ = expected[architecture]
        packages.append({
            "packageUrl": url,
            "languages": list(LANGUAGES),
            "architectures": [architecture],
            "isSilentInstall": True,
            "installerParameters": INSTALLER_PARAMETERS,
            "packageType": PACKAGE_TYPE,
        })
    payload = {"packages": packages}
    check_payload(version, sums, payload)
    return payload


def check_payload(version, sums, payload):
    expected = installers(version, sums)
    packages = payload.get("packages")
    if not isinstance(packages, list) or not packages:
        raise ValueError("Payload must include at least one package")
    found = {}
    for package in packages:
        if package.get("packageType") != PACKAGE_TYPE:
            raise ValueError(f"Unexpected packageType: {package.get('packageType')!r}")
        if package.get("isSilentInstall") is not True:
            raise ValueError("Every package must enable silent installation")
        if package.get("installerParameters") != INSTALLER_PARAMETERS:
            raise ValueError(f"Unexpected installerParameters: {package.get('installerParameters')!r}")
        if package.get("languages") != LANGUAGES:
            raise ValueError(f"Unexpected languages: {package.get('languages')!r}")
        arches = package.get("architectures")
        if not isinstance(arches, list) or len(arches) != 1 or arches[0] not in expected:
            raise ValueError(f"Unexpected architectures: {arches!r}")
        architecture = arches[0]
        if architecture in found:
            raise ValueError(f"Two {architecture} packages")
        found[architecture] = package.get("packageUrl")
    expected_urls = {arch: url for arch, (url, _) in expected.items()}
    if found != expected_urls:
        raise ValueError(f"Packages {found} are not the release's {expected_urls}")


def field(mapping, name, default=None):
    """Case-insensitive lookup: Store API JSON can arrive in camelCase or PascalCase."""
    if not isinstance(mapping, dict):
        return default
    if name in mapping:
        return mapping[name]
    lowered = name.lower()
    for key, value in mapping.items():
        if key.lower() == lowered:
            return value
    return default


def format_errors(errors):
    if not isinstance(errors, list) or not errors:
        return "unknown error"
    parts = []
    for error in errors:
        code = field(error, "code", "error")
        message = field(error, "message", "")
        target = field(error, "target")
        prefix = f"{code} ({target})" if target else str(code)
        parts.append(f"{prefix}: {message}" if message else prefix)
    return "; ".join(parts)


def load_config():
    """Return validated Store credentials from env, or None if not yet configured."""
    missing = [name for name in CONFIG_VARS if not os.environ.get(name, "").strip()]
    if missing:
        print(f"::warning::Microsoft Store credentials not configured ({', '.join(missing)}); "
              "skipping Store submission (scripts/release/README.md)")
        return None
    config = {name: os.environ[name].strip() for name in CONFIG_VARS}
    if not UUID_RE.fullmatch(config["MSSTORE_TENANT_ID"]):
        raise ValueError("MSSTORE_TENANT_ID must be a UUID")
    if not UUID_RE.fullmatch(config["MSSTORE_CLIENT_ID"]):
        raise ValueError("MSSTORE_CLIENT_ID must be a UUID")
    if not SELLER_ID_RE.fullmatch(config["MSSTORE_SELLER_ID"]):
        raise ValueError("MSSTORE_SELLER_ID must be numeric")
    if not PRODUCT_ID_RE.fullmatch(config["MSSTORE_PRODUCT_ID"]):
        raise ValueError("MSSTORE_PRODUCT_ID must be an alphanumeric Partner Center Product ID")
    return config


def fetch_token(config):
    body = urllib.parse.urlencode({
        "grant_type": "client_credentials",
        "client_id": config["MSSTORE_CLIENT_ID"],
        "client_secret": config["MSSTORE_CLIENT_SECRET"],
        "scope": STORE_SCOPE,
    }).encode("utf-8")
    request = urllib.request.Request(
        f"{LOGIN_BASE}/{config['MSSTORE_TENANT_ID']}/oauth2/v2.0/token",
        data=body,
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            data = json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as error:
        raise ValueError(f"Microsoft Entra token request failed with HTTP {error.code}") from None
    token = data.get("access_token")
    if not token:
        raise ValueError("Microsoft Entra token response contained no access_token")
    return token


def api_request(method, path, token, seller_id, body=None):
    headers = {
        "Authorization": f"Bearer {token}",
        "X-Seller-Account-Id": seller_id,
        "Accept": "application/json",
    }
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(f"{STORE_API}{path}", data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            raw = response.read().decode("utf-8")
            return json.loads(raw) if raw.strip() else {}
    except urllib.error.HTTPError as error:
        raw = error.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError:
            parsed = None
        if isinstance(parsed, dict) and field(parsed, "errors"):
            raise ValueError(f"Store API {method} {path} failed (HTTP {error.code}): "
                             f"{format_errors(field(parsed, 'errors'))}") from None
        raise ValueError(f"Store API {method} {path} failed with HTTP {error.code}") from None


def poll_ready(product_id, token, seller_id, *, timeout=POLL_TIMEOUT_SECONDS, interval=POLL_INTERVAL_SECONDS):
    deadline = time.monotonic() + timeout
    path = f"/submission/v1/product/{product_id}/status"
    while True:
        result = api_request("GET", path, token, seller_id)
        errors = field(result, "errors") or []
        fatal = [e for e in errors
                 if str(field(e, "target", "")).lower() != "packages"
                 or str(field(e, "code", "")).lower() == "packageuploaderror"]
        if fatal:
            raise ValueError(f"Store module status reported errors: {format_errors(fatal)}")
        if field(result, "isSuccess") is False:
            raise ValueError(f"Store module status check failed: {format_errors(errors)}")
        data = field(result, "responseData") or {}
        ongoing = field(data, "ongoingSubmissionId")
        if ongoing:
            raise ValueError(f"Product {product_id} already has an ongoing submission: {ongoing}")
        if field(data, "isReady") is True:
            return
        if time.monotonic() >= deadline:
            raise ValueError(f"Timed out waiting for Store product {product_id} to become ready")
        time.sleep(interval)


def submit(version, sums, *, poll_timeout=POLL_TIMEOUT_SECONDS, poll_interval=POLL_INTERVAL_SECONDS):
    payload = build_payload(version, sums)
    config = load_config()
    if config is None:
        return None
    product_id = config["MSSTORE_PRODUCT_ID"]
    seller_id = config["MSSTORE_SELLER_ID"]
    token = fetch_token(config)

    poll_ready(product_id, token, seller_id, timeout=poll_timeout, interval=poll_interval)

    updated = api_request("PUT", f"/submission/v1/product/{product_id}/packages", token, seller_id, payload)
    if not field(updated, "isSuccess") or field(updated, "responseData") is None:
        raise ValueError(f"Failed to update Store packages: {format_errors(field(updated, 'errors'))}")

    committed = api_request("POST", f"/submission/v1/product/{product_id}/packages/commit", token, seller_id)
    if not field(committed, "isSuccess"):
        raise ValueError(f"Failed to commit Store packages: {format_errors(field(committed, 'errors'))}")

    poll_ready(product_id, token, seller_id, timeout=poll_timeout, interval=poll_interval)

    submitted = api_request("POST", f"/submission/v1/product/{product_id}/submit", token, seller_id)
    data = field(submitted, "responseData") or {}
    if not field(submitted, "isSuccess"):
        raise ValueError(f"Failed to submit to Store: {format_errors(field(submitted, 'errors'))}")
    submission_id = field(data, "submissionId") or field(data, "ongoingSubmissionId")
    if not submission_id:
        raise ValueError("Store submission response returned no submissionId")
    print(f"Submitted Sheprd {version} to Microsoft Store (product {product_id}, submission {submission_id})")
    return submission_id


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("payload", "submit"):
        sub = commands.add_parser(name)
        sub.add_argument("version")
        sub.add_argument("sums", type=Path)
    args = parser.parse_args()
    if args.command == "payload":
        print(json.dumps(build_payload(args.version, args.sums), indent=2))
    else:
        submit(args.version, args.sums)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, json.JSONDecodeError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
