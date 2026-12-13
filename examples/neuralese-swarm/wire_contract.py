"""Zero-dependency Swarm Comms safetensors wire-contract loader and validator.

Reads `policies/swarm-comms-contract.json` (single source of truth shared with
`crates/swarm-comms` and `sdk/client`) and enforces fail-closed header validation
without importing PyTorch so CI can run `<1s` cross-language parity checks on
every PR without downloading 3 GB GPU wheels.
"""

from __future__ import annotations

import ipaddress
import json
import socket
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

_CONTRACT_PATH = Path(__file__).resolve().parents[2] / "policies" / "swarm-comms-contract.json"

_FALLBACK_CONTRACT: dict[str, Any] = {
    "version": 1,
    "allowed_api_dtypes": ["bf16", "fp16", "f16", "f32"],
    "allowed_safetensors_dtypes": ["BF16", "F16", "F32"],
    "dtype_byte_widths": {"BF16": 2, "F16": 2, "F32": 4},
    "allowed_layouts": ["kv"],
    "min_latent_packet_bytes": 64,
    "max_latent_packet_bytes": 4 * 1024 * 1024,
    "safetensors_header_prefix_bytes": 65_536,
    "max_safetensors_header_bytes": 65_528,
    "max_safetensors_metadata_keys": 8,
    "max_safetensors_metadata_bytes": 256,
    "max_safetensors_header_padding_bytes": 64,
    "max_safetensors_header_padding_strict_bytes": 8,
    "max_kv_slots": 256,
    "default_max_layer_l2_norm": 25_000.0,
}


def load_wire_contract() -> dict[str, Any]:
    if _CONTRACT_PATH.is_file():
        return json.loads(_CONTRACT_PATH.read_text(encoding="utf-8"))
    return dict(_FALLBACK_CONTRACT)


WIRE_CONTRACT: dict[str, Any] = load_wire_contract()

MIN_LATENT_PACKET_BYTES: int = int(WIRE_CONTRACT["min_latent_packet_bytes"])
MAX_LATENT_PACKET_BYTES: int = int(WIRE_CONTRACT["max_latent_packet_bytes"])
DEFAULT_MAX_LAYER_L2_NORM: float = float(WIRE_CONTRACT["default_max_layer_l2_norm"])
ALLOWED_WIRE_SAFETENSORS_DTYPES: frozenset[str] = frozenset(
    WIRE_CONTRACT["allowed_safetensors_dtypes"]
)
DTYPE_BYTE_WIDTHS: dict[str, int] = {
    str(k): int(v) for k, v in WIRE_CONTRACT["dtype_byte_widths"].items()
}
ALLOWED_LAYOUTS: frozenset[str] = frozenset(WIRE_CONTRACT["allowed_layouts"])
MAX_SAFETENSORS_HEADER_BYTES: int = int(WIRE_CONTRACT["max_safetensors_header_bytes"])
MAX_SAFETENSORS_METADATA_KEYS: int = int(WIRE_CONTRACT["max_safetensors_metadata_keys"])
MAX_SAFETENSORS_METADATA_BYTES: int = int(WIRE_CONTRACT["max_safetensors_metadata_bytes"])
MAX_SAFETENSORS_HEADER_PADDING_BYTES: int = int(
    WIRE_CONTRACT["max_safetensors_header_padding_bytes"]
)
MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES: int = int(
    WIRE_CONTRACT["max_safetensors_header_padding_strict_bytes"]
)
MAX_KV_SLOTS: int = int(WIRE_CONTRACT["max_kv_slots"])


MAX_SHAPE_RANK: int = 8


class LatentSecurityError(ValueError):
    """Raised when an untrusted latent packet violates integrity or norm bounds."""


def _reject_duplicate_json_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in pairs:
        if k in out:
            raise LatentSecurityError(f"rejected safetensors header with duplicate JSON key {k!r}")
        out[k] = v
    return out


def validate_kv_safetensors_header(
    raw_bytes: bytes, *, allow_metadata: bool = True
) -> dict[str, Any]:
    """Fail-closed raw header audit mirroring `crates/swarm-comms/src/safetensors.rs`."""
    if len(raw_bytes) < MIN_LATENT_PACKET_BYTES or len(raw_bytes) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"safetensors payload length ({len(raw_bytes)} B) outside {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
        )
    header_len = int.from_bytes(raw_bytes[:8], "little")
    if header_len < 2 or header_len > MAX_SAFETENSORS_HEADER_BYTES:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) outside 2..={MAX_SAFETENSORS_HEADER_BYTES}"
        )
    header_end = 8 + header_len
    if header_end >= len(raw_bytes):
        raise LatentSecurityError(
            f"safetensors header_end ({header_end} B) >= payload length ({len(raw_bytes)} B)"
        )
    try:
        header_str = raw_bytes[8:header_end].decode("utf-8")
        header_obj = json.loads(header_str, object_pairs_hook=_reject_duplicate_json_keys)
    except LatentSecurityError:
        raise
    except Exception as exc:
        raise LatentSecurityError(f"invalid safetensors header JSON: {exc}") from exc

    if not isinstance(header_obj, dict):
        raise LatentSecurityError("safetensors header JSON must be an object")

    compact_len = len(
        json.dumps(header_obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    )
    max_padding = (
        MAX_SAFETENSORS_HEADER_PADDING_BYTES
        if allow_metadata
        else MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES
    )
    if header_len > compact_len + max_padding:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) exceeds compact JSON "
            f"({compact_len} B + {max_padding} B padding allowance)"
        )

    data_len = len(raw_bytes) - header_end
    for key, val in header_obj.items():
        if key == "__metadata__":
            if not allow_metadata:
                raise LatentSecurityError("safetensors __metadata__ is forbidden in this mode")
            if not isinstance(val, dict):
                raise LatentSecurityError("safetensors __metadata__ must be a flat string map")
            if len(val) > MAX_SAFETENSORS_METADATA_KEYS:
                raise LatentSecurityError(
                    f"safetensors __metadata__ has {len(val)} keys (max {MAX_SAFETENSORS_METADATA_KEYS})"
                )
            for mk, mv in val.items():
                if not isinstance(mv, str):
                    raise LatentSecurityError(
                        f"safetensors __metadata__ value for {mk!r} must be a string"
                    )
            meta_bytes = len(
                json.dumps(val, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            )
            if meta_bytes > MAX_SAFETENSORS_METADATA_BYTES:
                raise LatentSecurityError(
                    f"safetensors __metadata__ ({meta_bytes} B) exceeds {MAX_SAFETENSORS_METADATA_BYTES} B cap"
                )
            continue
        if key not in ALLOWED_LAYOUTS:
            raise LatentSecurityError(
                f"unexpected safetensors tensor key {key!r}; expected packed 'kv'"
            )
        if not isinstance(val, dict):
            raise LatentSecurityError("safetensors 'kv' descriptor must be a JSON object")
        extra_fields = sorted(set(val.keys()) - {"dtype", "shape", "data_offsets"})
        if extra_fields:
            raise LatentSecurityError(
                f"safetensors 'kv' descriptor contains forbidden extra fields {extra_fields}"
            )
        st_dtype = val.get("dtype")
        if not isinstance(st_dtype, str) or st_dtype not in ALLOWED_WIRE_SAFETENSORS_DTYPES:
            raise LatentSecurityError(
                f"unsupported safetensors wire dtype {st_dtype!r}; allowed={sorted(ALLOWED_WIRE_SAFETENSORS_DTYPES)}"
            )
        shape = val.get("shape")
        if (
            not isinstance(shape, list)
            or not (1 <= len(shape) <= MAX_SHAPE_RANK)
            or not all(isinstance(d, int) and not isinstance(d, bool) and d > 0 for d in shape)
        ):
            raise LatentSecurityError(
                f"invalid safetensors 'kv' shape {shape!r} (expected rank 1..={MAX_SHAPE_RANK})"
            )
        offsets = val.get("data_offsets")
        if (
            not isinstance(offsets, list)
            or len(offsets) != 2
            or not all(isinstance(o, int) and not isinstance(o, bool) for o in offsets)
        ):
            raise LatentSecurityError(f"invalid safetensors 'kv' data_offsets {offsets!r}")
        start, end = offsets
        elems = 1
        byte_width = DTYPE_BYTE_WIDTHS[st_dtype]
        for d in shape:
            elems *= d
            if elems * byte_width > MAX_LATENT_PACKET_BYTES:
                raise LatentSecurityError(
                    f"safetensors 'kv' shape {shape!r} exceeds max packet byte cap ({MAX_LATENT_PACKET_BYTES} B)"
                )
        expected_span = elems * byte_width
        if start != 0 or end != expected_span or end != data_len:
            raise LatentSecurityError(
                f"safetensors 'kv' data_offsets [{start}, {end}) mismatch expected span {expected_span} B / data {data_len} B"
            )

    if "kv" not in header_obj:
        raise LatentSecurityError("safetensors header missing required 'kv' tensor")
    return header_obj


# ---------------------------------------------------------------------------
# Shared SSRF URL / IP / Host Validator (F5-2)
# Single source of truth used by both `protocol.py` (peer_direct_uri / blobs)
# and `models.py` (artifact downloads & redirect hops).
# ---------------------------------------------------------------------------

FORBIDDEN_IPV4_NETS: tuple[ipaddress.IPv4Network, ...] = (
    ipaddress.ip_network("0.0.0.0/8"),       # "this network" / unspecified
    ipaddress.ip_network("10.0.0.0/8"),      # RFC 1918 private
    ipaddress.ip_network("100.64.0.0/10"),   # RFC 6598 CGNAT / shared address space
    ipaddress.ip_network("127.0.0.0/8"),     # loopback
    ipaddress.ip_network("169.254.0.0/16"),  # link-local & cloud metadata (169.254.169.254)
    ipaddress.ip_network("172.16.0.0/12"),   # RFC 1918 private
    ipaddress.ip_network("192.0.0.0/24"),    # IETF protocol assignments
    ipaddress.ip_network("192.0.2.0/24"),    # TEST-NET-1
    ipaddress.ip_network("192.168.0.0/16"),  # RFC 1918 private
    ipaddress.ip_network("198.18.0.0/15"),   # benchmarking
    ipaddress.ip_network("198.51.100.0/24"), # TEST-NET-2
    ipaddress.ip_network("203.0.113.0/24"),  # TEST-NET-3
    ipaddress.ip_network("224.0.0.0/4"),     # multicast
    ipaddress.ip_network("240.0.0.0/4"),     # reserved & broadcast
)

FORBIDDEN_IPV6_NETS: tuple[ipaddress.IPv6Network, ...] = (
    ipaddress.ip_network("::/128"),          # unspecified
    ipaddress.ip_network("::1/128"),         # loopback
    ipaddress.ip_network("::/96"),           # deprecated IPv4-compatible IPv6
    ipaddress.ip_network("64:ff9b::/96"),    # RFC 6052 well-known NAT64 prefix
    ipaddress.ip_network("64:ff9b:1::/48"),  # RFC 8215 local-use NAT64 prefix
    ipaddress.ip_network("100::/64"),        # RFC 6666 discard-only
    ipaddress.ip_network("2001::/32"),       # Teredo tunneling
    ipaddress.ip_network("2001:db8::/32"),   # documentation
    ipaddress.ip_network("2002::/16"),       # 6to4 tunneling
    ipaddress.ip_network("fc00::/7"),        # ULA (includes fd00:ec2::254 AWS IMDSv2)
    ipaddress.ip_network("fd00:ec2::254/128"),  # explicit AWS IMDSv2 IPv6 metadata
    ipaddress.ip_network("fe80::/10"),       # link-local
    ipaddress.ip_network("fec0::/10"),       # deprecated site-local
    ipaddress.ip_network("ff00::/8"),        # multicast
)

FORBIDDEN_HOSTS: frozenset[str] = frozenset(
    {
        "localhost",
        "localhost.localdomain",
        "metadata",
        "metadata.google.internal",
        "metadata.goog",
        "metadata.aws.internal",
        "instance-data",
    }
)

FORBIDDEN_HOST_SUFFIXES: tuple[str, ...] = (
    ".local",
    ".internal",
    ".localhost",
    ".localdomain",
    ".nip.io",
    ".sslip.io",
    ".xip.io",
    ".localtest.me",
    ".lvh.me",
)


def _normalize_host(host: str) -> str:
    return host.strip().strip("[]").lower().rstrip(".")


def is_forbidden_ip(ip_obj: ipaddress.IPv4Address | ipaddress.IPv6Address | str) -> bool:
    """Return True if `ip_obj` is non-global, private, loopback, link-local,
    multicast, reserved, unspecified, IPv4-mapped IPv6 to a forbidden IPv4,
    NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), or cloud metadata (`169.254.169.254`, `fd00:ec2::254`).
    """
    if isinstance(ip_obj, str):
        raw = ip_obj.strip().strip("[]").split("%", 1)[0]
        ip_obj = ipaddress.ip_address(raw)
    if isinstance(ip_obj, ipaddress.IPv6Address):
        if ip_obj.ipv4_mapped is not None:
            return is_forbidden_ip(ip_obj.ipv4_mapped)
        if ip_obj.sixtofour is not None or ip_obj.teredo is not None:
            return True
        if any(ip_obj in net for net in FORBIDDEN_IPV6_NETS):
            return True
        if getattr(ip_obj, "is_site_local", False):
            return True
    else:
        if any(ip_obj in net for net in FORBIDDEN_IPV4_NETS):
            return True
    return (
        not ip_obj.is_global
        or ip_obj.is_private
        or ip_obj.is_loopback
        or ip_obj.is_link_local
        or ip_obj.is_multicast
        or ip_obj.is_reserved
        or ip_obj.is_unspecified
    )


def is_forbidden_host(host: str) -> bool:
    """Return True if `host` is a forbidden local/metadata/DNS-rebinding hostname or forbidden IP literal."""
    norm = _normalize_host(host)
    if not norm:
        return True
    try:
        literal = ipaddress.ip_address(norm.split("%", 1)[0])
    except ValueError:
        literal = None
    if literal is not None:
        return is_forbidden_ip(literal)
    return norm in FORBIDDEN_HOSTS or norm.endswith(FORBIDDEN_HOST_SUFFIXES)


def resolve_and_validate_host_ips(
    host: str,
    port: int,
    *,
    allowed_hosts: frozenset[str] | None = None,
    exc_cls: type[Exception] = ValueError,
    label: str = "url",
    url: str | None = None,
) -> list[str]:
    """Validate `host` policy, resolve DNS once, reject if ANY IP is forbidden, and return validated IPs."""
    norm = _normalize_host(host)
    target_desc = url if url is not None else norm
    if not norm:
        raise exc_cls(f"{label} has empty hostname: {target_desc!r}")

    try:
        literal = ipaddress.ip_address(norm.split("%", 1)[0])
    except ValueError:
        literal = None

    if literal is not None:
        if is_forbidden_ip(literal):
            raise exc_cls(f"{label} points to forbidden IP address {literal}: {target_desc!r}")
        if allowed_hosts is not None and norm not in allowed_hosts:
            raise exc_cls(f"{label} host {norm!r} is not in allowed hosts: {sorted(allowed_hosts)}")
        return [str(literal)]

    if is_forbidden_host(norm):
        raise exc_cls(f"{label} points to forbidden local/metadata host {norm!r}: {target_desc!r}")
    if allowed_hosts is not None and norm not in allowed_hosts:
        raise exc_cls(f"{label} host {norm!r} is not in allowed hosts: {sorted(allowed_hosts)}")

    try:
        infos = socket.getaddrinfo(norm, port, type=socket.SOCK_STREAM)
    except OSError as exc:
        raise exc_cls(f"failed to resolve {label} host {norm!r}: {exc}") from exc
    if not infos:
        raise exc_cls(f"{label} host {norm!r} resolved to no IP addresses")

    validated_ips: list[str] = []
    seen: set[str] = set()
    for _family, _socktype, _proto, _canonname, sockaddr in infos:
        ip_str = str(sockaddr[0]).split("%", 1)[0]
        resolved_ip = ipaddress.ip_address(ip_str)
        if is_forbidden_ip(resolved_ip):
            raise exc_cls(
                f"{label} host {norm!r} resolved to forbidden IP {ip_str}: {target_desc!r}"
            )
        if ip_str not in seen:
            seen.add(ip_str)
            validated_ips.append(ip_str)
    return validated_ips


def validate_ssrf_url(
    url: str,
    *,
    allow_local: bool = False,
    resolve_dns: bool = True,
    allowed_hosts: frozenset[str] | None = None,
    allowed_ports: tuple[int | None, ...] | None = None,
    exc_cls: type[Exception] = ValueError,
    label: str = "url",
) -> tuple[str, list[str]]:
    """Validate an outbound URL against SSRF (scheme, userinfo, port, IP/host/metadata/NAT64, DNS)."""
    parsed = urlparse(url)
    raw_host = (parsed.hostname or "").strip()
    if not raw_host or parsed.username or parsed.password:
        raise exc_cls(f"{label} invalid or contains userinfo: {url!r}")

    if allow_local:
        if parsed.scheme not in ("http", "https"):
            raise exc_cls(f"{label} unsupported scheme: {parsed.scheme!r}")
        return url, []

    if parsed.scheme != "https":
        raise exc_cls(f"{label} must be HTTPS without userinfo: {url!r}")
    if allowed_ports is not None and parsed.port not in allowed_ports:
        raise exc_cls(f"{label} uses forbidden port {parsed.port}: {url!r}")

    norm = _normalize_host(raw_host)
    if not norm:
        raise exc_cls(f"{label} has empty hostname: {url!r}")

    # Direct IP literal check before hostname/allowlist/DNS checks
    try:
        literal = ipaddress.ip_address(norm.split("%", 1)[0])
    except ValueError:
        literal = None
    if literal is not None:
        if is_forbidden_ip(literal):
            raise exc_cls(f"{label} points to forbidden IP address {literal}: {url!r}")
        if allowed_hosts is not None and norm not in allowed_hosts:
            raise exc_cls(f"{label} host {norm!r} is not in allowed hosts: {sorted(allowed_hosts)}")
        return url, [str(literal)]

    if is_forbidden_host(norm):
        raise exc_cls(f"{label} points to forbidden local/metadata host {norm!r}: {url!r}")
    if allowed_hosts is not None and norm not in allowed_hosts:
        raise exc_cls(f"{label} host {norm!r} is not in allowed hosts: {sorted(allowed_hosts)}")

    if not resolve_dns:
        return url, []

    ips = resolve_and_validate_host_ips(
        norm,
        parsed.port or 443,
        allowed_hosts=allowed_hosts,
        exc_cls=exc_cls,
        label=label,
        url=url,
    )
    return url, ips


def verify_httpx_response_peer_ip(
    response: Any,
    *,
    exc_cls: type[Exception] = ValueError,
    label: str = "url",
) -> None:
    """Defense-in-depth: re-verify the connected socket peer IP after TCP connect."""
    extensions = getattr(response, "extensions", None)
    if not isinstance(extensions, dict):
        return
    stream = extensions.get("network_stream")
    if stream is None or not hasattr(stream, "get_extra_info"):
        return
    peername = stream.get_extra_info("peername")
    if not peername:
        return
    raw_ip = str(peername[0]).split("%", 1)[0]
    try:
        ip_obj = ipaddress.ip_address(raw_ip)
    except ValueError as exc:
        raise exc_cls(f"{label} connected to non-IP peer address: {raw_ip!r}") from exc
    if is_forbidden_ip(ip_obj):
        raise exc_cls(f"{label} connected to forbidden IP {raw_ip}")


def make_ssrf_guarded_httpx_transport(
    *,
    exc_cls: type[Exception] = ValueError,
    allowed_hosts: frozenset[str] | None = None,
    label: str = "url",
) -> Any:
    """Return an `httpx.HTTPTransport` that resolves & validates DNS once per TCP connect,
    eliminating DNS-rebinding TOCTOU by connecting directly to a validated IP while
    preserving original hostname SNI and TLS certificate verification.
    """
    import httpcore
    import httpx

    class _SSRFGuardedBackend(httpcore.SyncBackend):
        def connect_tcp(
            self,
            host: str,
            port: int,
            timeout: float | None = None,
            local_address: str | None = None,
            socket_options: Any = None,
        ) -> Any:
            validated_ips = resolve_and_validate_host_ips(
                host,
                port,
                allowed_hosts=allowed_hosts,
                exc_cls=exc_cls,
                label=label,
            )
            last_exc: Exception | None = None
            for ip_str in validated_ips:
                try:
                    return super().connect_tcp(
                        ip_str,
                        port,
                        timeout=timeout,
                        local_address=local_address,
                        socket_options=socket_options,
                    )
                except Exception as exc:
                    last_exc = exc
                    continue
            assert last_exc is not None
            raise last_exc

    transport = httpx.HTTPTransport(trust_env=False)
    transport._pool._network_backend = _SSRFGuardedBackend()
    return transport
