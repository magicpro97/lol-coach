"""Shared human-readable log helper: ISO 8601 local time with UTC offset prefix."""
from __future__ import annotations

import sys
from datetime import datetime


def ts() -> str:
    """Local time, e.g. 2026-11-30T14:05:09+07:00."""
    return datetime.now().astimezone().isoformat(timespec="seconds")


def log(msg: str = "", file=None) -> None:
    """Print a log line for humans (console/file). Not for JSON stdout protocol lines."""
    print(f"{ts()} {msg}", file=file if file is not None else sys.stdout, flush=True)
