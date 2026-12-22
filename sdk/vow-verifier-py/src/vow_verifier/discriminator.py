"""Anchor account, instruction, and event discriminator helpers. Mirrors TS reference."""

from __future__ import annotations

import hashlib


def anchor_discriminator(account_kind: str) -> bytes:
    """Anchor account discriminator: ``sha256("account:" + name)[0..8]``."""
    preimage = f"account:{account_kind}".encode("utf-8")
    return hashlib.sha256(preimage).digest()[:8]


def anchor_instruction_discriminator(instruction_name: str) -> bytes:
    """Anchor instruction discriminator: ``sha256("global:" + name)[0..8]``."""
    preimage = f"global:{instruction_name}".encode("utf-8")
    return hashlib.sha256(preimage).digest()[:8]


def anchor_event_discriminator(event_name: str) -> bytes:
    """Anchor event discriminator: ``sha256("event:" + name)[0..8]``."""
    preimage = f"event:{event_name}".encode("utf-8")
    return hashlib.sha256(preimage).digest()[:8]
