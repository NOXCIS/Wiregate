#!/usr/bin/env python3
"""
WireGate async concurrency benchmark.

Measures throughput and latency (p50/p95/p99) for read-oriented API endpoints
at ramping concurrency levels.  Informational only — not a pass/fail stress suite.

HTTP client backend:
  - Prefer aiohttp when installed (true async concurrency, lower overhead).
  - Falls back to urllib + ThreadPoolExecutor when aiohttp is missing.

Optional host dependency (not required for WireGate runtime):
    pip install aiohttp
"""
from __future__ import annotations

import argparse
import asyncio
import http.cookiejar
import json
import os
import ssl
import statistics
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence

try:
    import aiohttp

    HAS_AIOHTTP = True
except ImportError:
    HAS_AIOHTTP = False

ROOT_DIR = Path(__file__).resolve().parent.parent
DEFAULT_URL = "https://127.0.0.1:6060"
VALID_WG_KEY = "A" * 43 + "="


def load_env_file(env_path: Path) -> None:
    if not env_path.is_file():
        return
    for raw in env_path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[7:]
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        if not key.isidentifier():
            continue
        if len(val) >= 2 and val[0] == val[-1] and val[0] in "\"'":
            val = val[1:-1]
        os.environ.setdefault(key, val)


def load_cookies_from_file(path: Path) -> Dict[str, str]:
    cookies: Dict[str, str] = {}
    if not path.is_file():
        return cookies
    # curl writes HttpOnly cookies with a `#HttpOnly_` prefix, which
    # http.cookiejar.MozillaCookieJar treats as a comment (it loads zero
    # cookies), leaving the benchmark unauthenticated. Parse the Netscape
    # format directly so both plain and HttpOnly entries are honoured.
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return cookies
    for raw in lines:
        line = raw.strip()
        if not line:
            continue
        if line.startswith("#HttpOnly_"):
            line = line[len("#HttpOnly_") :]
        elif line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) >= 7:
            cookies[fields[5]] = fields[6]
    return cookies


def read_text_file(path: Optional[str]) -> str:
    if not path:
        return ""
    p = Path(path)
    return p.read_text(encoding="utf-8", errors="replace").strip() if p.is_file() else ""


def parse_concurrency(raw: str) -> List[int]:
    levels: List[int] = []
    for chunk in raw.replace(" ", ",").split(","):
        chunk = chunk.strip()
        if not chunk:
            continue
        n = int(chunk)
        if n < 1:
            raise ValueError(f"concurrency must be >= 1, got {n}")
        levels.append(n)
    if not levels:
        raise ValueError("no concurrency levels provided")
    return sorted(set(levels))


def percentile(sorted_vals: Sequence[float], pct: float) -> float:
    if not sorted_vals:
        return 0.0
    if len(sorted_vals) == 1:
        return float(sorted_vals[0])
    k = (len(sorted_vals) - 1) * (pct / 100.0)
    f = int(k)
    c = min(f + 1, len(sorted_vals) - 1)
    if f == c:
        return float(sorted_vals[f])
    return float(sorted_vals[f] + (sorted_vals[c] - sorted_vals[f]) * (k - f))


def summarize_latencies(latencies_ms: List[float]) -> Dict[str, float]:
    if not latencies_ms:
        return {"min_ms": 0, "max_ms": 0, "mean_ms": 0, "p50_ms": 0, "p95_ms": 0, "p99_ms": 0}
    ordered = sorted(latencies_ms)
    return {
        "min_ms": round(ordered[0], 2),
        "max_ms": round(ordered[-1], 2),
        "mean_ms": round(statistics.mean(ordered), 2),
        "p50_ms": round(percentile(ordered, 50), 2),
        "p95_ms": round(percentile(ordered, 95), 2),
        "p99_ms": round(percentile(ordered, 99), 2),
    }


def redis_payload() -> Dict[str, Any]:
    ops = [["get", f"wiregate:bench:key:{i}", None] for i in range(20)]
    return {"operations": ops}


def file_payload() -> Dict[str, Any]:
    paths = [
        "/WireGate",
        "/WireGate/wiregate.sh",
        "/WireGate/wiregate-server",
        "/etc/os-release",
        "/proc/version",
    ]
    ops: List[List[Any]] = []
    for path in paths:
        ops.append(["exists", path, None])
        ops.append(["read", path, None])
    return {"operations": ops}


def validation_payload() -> Dict[str, Any]:
    peers = []
    for i in range(8):
        peers.append(
            {
                "id": f"bench_peer_{i}",
                "name": f"Benchmark Peer {i}",
                "public_key": VALID_WG_KEY,
                "allowed_ips": f"10.0.{i % 250}.1/32",
            }
        )
    return {"peers_data": peers}


@dataclass
class Scenario:
    name: str
    method: str
    path: str
    body_fn: Optional[Callable[[], Optional[Dict[str, Any]]]] = None
    needs_auth: bool = True


SCENARIOS: List[Scenario] = [
    Scenario("health", "GET", "/api/health", needs_auth=False),
    Scenario("getConfigurations", "GET", "/api/getConfigurations"),
    Scenario("threadPool_redis", "POST", "/api/threadPool/bulkRedisOps", redis_payload),
    Scenario("threadPool_file", "POST", "/api/threadPool/bulkFileOps", file_payload),
    Scenario(
        "processPool_validation",
        "POST",
        "/api/processPool/bulkPeerValidation",
        validation_payload,
    ),
]


@dataclass
class RequestResult:
    ok: bool
    latency_ms: float
    status: int
    error: str = ""


@dataclass
class LevelResult:
    scenario: str
    concurrency: int
    requests: int
    total_time_s: float
    success_count: int
    error_count: int
    rps: float
    latencies_ms: List[float] = field(default_factory=list)
    stats: Dict[str, float] = field(default_factory=dict)


class CookieJar:
    def __init__(self) -> None:
        self._cookies: Dict[str, str] = {}

    def load_file(self, path: Path) -> None:
        self._cookies.update(load_cookies_from_file(path))

    def update_from_headers(self, headers: Any) -> None:
        if hasattr(headers, "getall"):
            values = headers.getall("Set-Cookie", [])
        else:
            raw = headers.get("Set-Cookie") if headers else None
            values = [raw] if raw else []
        for item in values:
            if not item:
                continue
            pair = item.split(";", 1)[0]
            if "=" in pair:
                name, val = pair.split("=", 1)
                self._cookies[name.strip()] = val.strip()

    def header(self) -> str:
        return "; ".join(f"{k}={v}" for k, v in self._cookies.items())


def authenticate_sync(base_url: str, username: str, password: str, jar: CookieJar, insecure: bool) -> str:
    ctx = ssl._create_unverified_context() if insecure else None
    payload = json.dumps({"username": username, "password": password}).encode()
    req = urllib.request.Request(
        f"{base_url}/api/authenticate",
        data=payload,
        method="POST",
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, context=ctx, timeout=60) as resp:
        jar.update_from_headers(resp.headers)
        body = json.loads(resp.read().decode())
    if not body.get("status"):
        raise RuntimeError(f"authentication failed: {body.get('message', body)}")

    csrf_req = urllib.request.Request(
        f"{base_url}/api/csrf-token",
        method="GET",
        headers={"Cookie": jar.header(), "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(csrf_req, context=ctx, timeout=60) as resp:
        jar.update_from_headers(resp.headers)
        csrf_body = json.loads(resp.read().decode())
    token = csrf_body.get("csrf_token") or csrf_body.get("token") or csrf_body.get("data")
    if isinstance(token, dict):
        token = token.get("csrf_token") or token.get("token")
    if not token:
        raise RuntimeError("failed to obtain CSRF token")
    return str(token)


class UrllibBackend:
    def __init__(self, base_url: str, jar: CookieJar, csrf: str, insecure: bool) -> None:
        self.base_url = base_url.rstrip("/")
        self.jar = jar
        self.csrf = csrf
        self.ctx = ssl._create_unverified_context() if insecure else None

    def request(self, method: str, path: str, body: Optional[Dict[str, Any]], needs_auth: bool) -> RequestResult:
        url = f"{self.base_url}{path}"
        data = None
        headers = {"Content-Type": "application/json"}
        if needs_auth:
            cookie = self.jar.header()
            if cookie:
                headers["Cookie"] = cookie
        if method != "GET" and body is not None:
            data = json.dumps(body).encode()
            if needs_auth and self.csrf:
                headers["X-CSRF-Token"] = self.csrf
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        start = time.perf_counter()
        try:
            with urllib.request.urlopen(req, context=self.ctx, timeout=120) as resp:
                raw = resp.read()
                latency_ms = (time.perf_counter() - start) * 1000.0
                ok = 200 <= resp.status < 300
                if ok and raw:
                    try:
                        parsed = json.loads(raw.decode())
                        if isinstance(parsed, dict) and parsed.get("status") is False:
                            ok = False
                    except json.JSONDecodeError:
                        pass
                return RequestResult(ok=ok, latency_ms=latency_ms, status=resp.status)
        except urllib.error.HTTPError as exc:
            latency_ms = (time.perf_counter() - start) * 1000.0
            return RequestResult(ok=False, latency_ms=latency_ms, status=exc.code, error=str(exc))
        except Exception as exc:  # noqa: BLE001 — benchmark client
            latency_ms = (time.perf_counter() - start) * 1000.0
            return RequestResult(ok=False, latency_ms=latency_ms, status=0, error=str(exc))


class AiohttpBackend:
    def __init__(self, base_url: str, jar: CookieJar, csrf: str, insecure: bool) -> None:
        self.base_url = base_url.rstrip("/")
        self.jar = jar
        self.csrf = csrf
        self.insecure = insecure
        self._session: Optional[aiohttp.ClientSession] = None

    async def __aenter__(self) -> "AiohttpBackend":
        connector = aiohttp.TCPConnector(ssl=False if self.insecure else None)
        self._session = aiohttp.ClientSession(
            connector=connector,
            cookies={k: v for k, v in self.jar._cookies.items()},
            timeout=aiohttp.ClientTimeout(total=120),
        )
        return self

    async def __aexit__(self, *args: Any) -> None:
        if self._session:
            await self._session.close()

    async def request(
        self, method: str, path: str, body: Optional[Dict[str, Any]], needs_auth: bool
    ) -> RequestResult:
        assert self._session is not None
        url = f"{self.base_url}{path}"
        headers = {"Content-Type": "application/json"}
        if method != "GET" and needs_auth and self.csrf:
            headers["X-CSRF-Token"] = self.csrf
        start = time.perf_counter()
        try:
            async with self._session.request(method, url, json=body, headers=headers) as resp:
                raw = await resp.read()
                latency_ms = (time.perf_counter() - start) * 1000.0
                ok = 200 <= resp.status < 300
                if ok and raw:
                    try:
                        parsed = json.loads(raw.decode())
                        if isinstance(parsed, dict) and parsed.get("status") is False:
                            ok = False
                    except json.JSONDecodeError:
                        pass
                return RequestResult(ok=ok, latency_ms=latency_ms, status=resp.status)
        except Exception as exc:  # noqa: BLE001
            latency_ms = (time.perf_counter() - start) * 1000.0
            status = getattr(exc, "status", 0) or 0
            return RequestResult(ok=False, latency_ms=latency_ms, status=int(status), error=str(exc))


async def run_level_aiohttp(
    backend: AiohttpBackend,
    scenario: Scenario,
    concurrency: int,
    requests: int,
) -> LevelResult:
    sem = asyncio.Semaphore(concurrency)
    latencies: List[float] = []
    success = 0
    errors = 0

    async def one(_: int) -> None:
        nonlocal success, errors
        async with sem:
            body = scenario.body_fn() if scenario.body_fn else None
            result = await backend.request(scenario.method, scenario.path, body, scenario.needs_auth)
            latencies.append(result.latency_ms)
            if result.ok:
                success += 1
            else:
                errors += 1

    start = time.perf_counter()
    await asyncio.gather(*(one(i) for i in range(requests)))
    total = time.perf_counter() - start
    stats = summarize_latencies(latencies)
    return LevelResult(
        scenario=scenario.name,
        concurrency=concurrency,
        requests=requests,
        total_time_s=round(total, 3),
        success_count=success,
        error_count=errors,
        rps=round(success / total, 2) if total > 0 else 0.0,
        latencies_ms=[round(x, 2) for x in latencies],
        stats=stats,
    )


def run_level_urllib(
    backend: UrllibBackend,
    scenario: Scenario,
    concurrency: int,
    requests: int,
) -> LevelResult:
    from concurrent.futures import ThreadPoolExecutor, as_completed

    latencies: List[float] = []
    success = 0
    errors = 0
    start = time.perf_counter()

    def one(_: int) -> RequestResult:
        body = scenario.body_fn() if scenario.body_fn else None
        return backend.request(scenario.method, scenario.path, body, scenario.needs_auth)

    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        futures = [pool.submit(one, i) for i in range(requests)]
        for fut in as_completed(futures):
            result = fut.result()
            latencies.append(result.latency_ms)
            if result.ok:
                success += 1
            else:
                errors += 1

    total = time.perf_counter() - start
    stats = summarize_latencies(latencies)
    return LevelResult(
        scenario=scenario.name,
        concurrency=concurrency,
        requests=requests,
        total_time_s=round(total, 3),
        success_count=success,
        error_count=errors,
        rps=round(success / total, 2) if total > 0 else 0.0,
        latencies_ms=[round(x, 2) for x in latencies],
        stats=stats,
    )


def print_table(results: List[LevelResult]) -> None:
    header = (
        f"{'Scenario':<24} {'Conc':>5} {'Reqs':>5} {'OK':>5} {'Err':>4} "
        f"{'RPS':>8} {'p50':>8} {'p95':>8} {'p99':>8} {'mean':>8}"
    )
    print("")
    print("WireGate Async Concurrency Benchmark")
    print("=" * len(header))
    print(header)
    print("-" * len(header))
    for row in results:
        s = row.stats
        print(
            f"{row.scenario:<24} {row.concurrency:>5} {row.requests:>5} "
            f"{row.success_count:>5} {row.error_count:>4} {row.rps:>8.2f} "
            f"{s.get('p50_ms', 0):>7.1f} {s.get('p95_ms', 0):>7.1f} "
            f"{s.get('p99_ms', 0):>7.1f} {s.get('mean_ms', 0):>7.1f}"
        )
    print("")


async def run_benchmark_async(
    base_url: str,
    concurrency_levels: List[int],
    requests_per_level: int,
    cookie_file: Optional[str],
    csrf_file: Optional[str],
    output: Optional[str],
    insecure: bool,
    scenario_names: Optional[List[str]] = None,
) -> Path:
    load_env_file(ROOT_DIR / ".env")
    username = os.environ.get("TEST_USERNAME") or os.environ.get("WGD_USER") or "admin"
    password = os.environ.get("TEST_PASSWORD") or os.environ.get("WGD_PASS") or "admin"

    jar = CookieJar()
    csrf = read_text_file(csrf_file)
    if cookie_file:
        jar.load_file(Path(cookie_file))
    if not jar.header():
        csrf = authenticate_sync(base_url, username, password, jar, insecure)

    backend_name = "aiohttp" if HAS_AIOHTTP else "urllib+threads"
    started_at = datetime.now(timezone.utc).isoformat()
    all_results: List[LevelResult] = []

    scenarios = SCENARIOS
    if scenario_names:
        wanted = set(scenario_names)
        scenarios = [s for s in SCENARIOS if s.name in wanted]
        if not scenarios:
            raise ValueError(f"no matching scenarios: {scenario_names}")

    if HAS_AIOHTTP:
        async with AiohttpBackend(base_url, jar, csrf, insecure) as backend:
            for scenario in scenarios:
                for level in concurrency_levels:
                    all_results.append(
                        await run_level_aiohttp(backend, scenario, level, requests_per_level)
                    )
    else:
        backend = UrllibBackend(base_url, jar, csrf, insecure)
        for scenario in scenarios:
            for level in concurrency_levels:
                all_results.append(run_level_urllib(backend, scenario, level, requests_per_level))

    print_table(all_results)

    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_path = Path(output) if output else ROOT_DIR / "test-results" / f"async-benchmark-{ts}.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "started_at": started_at,
        "finished_at": datetime.now(timezone.utc).isoformat(),
        "base_url": base_url,
        "backend": backend_name,
        "requests_per_level": requests_per_level,
        "concurrency_levels": concurrency_levels,
        "results": [
            {
                "scenario": r.scenario,
                "concurrency": r.concurrency,
                "requests": r.requests,
                "total_time_s": r.total_time_s,
                "success_count": r.success_count,
                "error_count": r.error_count,
                "rps": r.rps,
                "latencies_ms": r.latencies_ms,
                **r.stats,
            }
            for r in all_results
        ],
    }
    out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(f"Results written to {out_path}")
    return out_path


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="WireGate async concurrency benchmark")
    parser.add_argument("--url", default=os.environ.get("TEST_APP_URL", DEFAULT_URL))
    parser.add_argument(
        "--concurrency",
        default=os.environ.get("ASYNC_BENCH_CONCURRENCY", "1,10,25,50,100,200"),
        help="Comma-separated concurrency levels",
    )
    parser.add_argument(
        "--requests-per-level",
        type=int,
        default=int(os.environ.get("ASYNC_BENCH_REQUESTS", "200")),
    )
    parser.add_argument("--cookie-file", default=os.environ.get("COOKIE_FILE"))
    parser.add_argument("--csrf-file", default=os.environ.get("CSRF_TOKEN_FILE"))
    parser.add_argument("--output", default=os.environ.get("ASYNC_BENCH_OUTPUT"))
    parser.add_argument(
        "--insecure",
        action="store_true",
        default=os.environ.get("CURL_INSECURE", "1") == "1",
        help="Disable TLS certificate verification (default for self-signed dashboard cert)",
    )
    parser.add_argument(
        "--scenarios",
        default=os.environ.get("ASYNC_BENCH_SCENARIOS", ""),
        help="Comma-separated scenario names (default: all)",
    )
    args = parser.parse_args(argv)

    try:
        levels = parse_concurrency(args.concurrency)
    except ValueError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if args.requests_per_level < 1:
        print("error: --requests-per-level must be >= 1", file=sys.stderr)
        return 2

    if not HAS_AIOHTTP:
        print("note: aiohttp not installed; using urllib + ThreadPoolExecutor fallback", file=sys.stderr)

    scenario_names: Optional[List[str]] = None
    if args.scenarios.strip():
        scenario_names = [s.strip() for s in args.scenarios.split(",") if s.strip()]

    try:
        asyncio.run(
            run_benchmark_async(
                args.url.rstrip("/"),
                levels,
                args.requests_per_level,
                args.cookie_file,
                args.csrf_file,
                args.output,
                args.insecure,
                scenario_names,
            )
        )
    except Exception as exc:  # noqa: BLE001
        print(f"benchmark failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
