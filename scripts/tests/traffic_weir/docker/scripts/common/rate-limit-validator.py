#!/usr/bin/env python3
"""
Rate Limit Validator for traffic-weir

Validates that traffic shaping is working correctly by running bandwidth tests
and comparing results against expected rate limits.

Usage:
    rate-limit-validator.py <server_ip> --upload-limit <kbps> --download-limit <kbps>
"""

import sys
import os
import subprocess
import json
import time
import argparse
import shutil
from typing import Dict, List, Tuple
from dataclasses import dataclass, asdict


@dataclass
class TestResult:
    test_name: str
    passed: bool
    expected_kbps: float
    measured_kbps: float
    deviation_percent: float
    tolerance_percent: float
    details: str


def run_bandwidth_test(server_ip: str, duration: int, direction: str) -> float:
    """Run iperf3 bandwidth test and return Kbps"""
    cmd = ["iperf3", "-c", server_ip, "-t", str(duration), "-J"]
    if direction == "download":
        cmd.append("-R")
    
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=duration + 30)
        if result.returncode != 0:
            return 0.0
        
        data = json.loads(result.stdout)
        if direction == "download":
            bps = data.get("end", {}).get("sum_received", {}).get("bits_per_second", 0)
        else:
            bps = data.get("end", {}).get("sum_sent", {}).get("bits_per_second", 0)
        
        return bps / 1000  # Convert to Kbps
        
    except Exception as e:
        print(f"Bandwidth test error: {e}", file=sys.stderr)
        return 0.0


def validate_rate(measured_kbps: float, expected_kbps: float, tolerance: float) -> Tuple[bool, float]:
    """Validate measured rate against expected rate"""
    if expected_kbps <= 0:
        return True, 0.0
    
    deviation = ((measured_kbps - expected_kbps) / expected_kbps) * 100
    
    lower = expected_kbps * (1 - tolerance / 100)
    upper = expected_kbps * (1 + tolerance / 100)
    
    passed = lower <= measured_kbps <= upper
    return passed, deviation


def run_test_suite(
    server_ip: str,
    upload_limit: float,
    download_limit: float,
    duration: int,
    tolerance: float,
    iterations: int
) -> List[TestResult]:
    """Run complete test suite"""
    results = []
    
    # Test upload limit
    if upload_limit > 0:
        print(f"\n{'='*60}", file=sys.stderr)
        print(f"Testing Upload Rate Limit: {upload_limit} Kbps", file=sys.stderr)
        print(f"{'='*60}", file=sys.stderr)
        
        upload_measurements = []
        for i in range(iterations):
            print(f"  Iteration {i+1}/{iterations}...", file=sys.stderr)
            measured = run_bandwidth_test(server_ip, duration, "upload")
            upload_measurements.append(measured)
            print(f"    Measured: {measured:.2f} Kbps", file=sys.stderr)
            if i < iterations - 1:
                time.sleep(2)
        
        avg_upload = sum(upload_measurements) / len(upload_measurements)
        passed, deviation = validate_rate(avg_upload, upload_limit, tolerance)
        
        results.append(TestResult(
            test_name="Upload Rate Limit",
            passed=passed,
            expected_kbps=upload_limit,
            measured_kbps=round(avg_upload, 2),
            deviation_percent=round(deviation, 2),
            tolerance_percent=tolerance,
            details=f"Measurements: {[round(m, 2) for m in upload_measurements]}"
        ))
        
        status = "PASS" if passed else "FAIL"
        print(f"\n  Result: {status}", file=sys.stderr)
        print(f"  Average: {avg_upload:.2f} Kbps (expected: {upload_limit} Kbps)", file=sys.stderr)
        print(f"  Deviation: {deviation:+.2f}%", file=sys.stderr)
    
    # Test download limit
    if download_limit > 0:
        print(f"\n{'='*60}", file=sys.stderr)
        print(f"Testing Download Rate Limit: {download_limit} Kbps", file=sys.stderr)
        print(f"{'='*60}", file=sys.stderr)
        
        download_measurements = []
        for i in range(iterations):
            print(f"  Iteration {i+1}/{iterations}...", file=sys.stderr)
            measured = run_bandwidth_test(server_ip, duration, "download")
            download_measurements.append(measured)
            print(f"    Measured: {measured:.2f} Kbps", file=sys.stderr)
            if i < iterations - 1:
                time.sleep(2)
        
        avg_download = sum(download_measurements) / len(download_measurements)
        passed, deviation = validate_rate(avg_download, download_limit, tolerance)
        
        results.append(TestResult(
            test_name="Download Rate Limit",
            passed=passed,
            expected_kbps=download_limit,
            measured_kbps=round(avg_download, 2),
            deviation_percent=round(deviation, 2),
            tolerance_percent=tolerance,
            details=f"Measurements: {[round(m, 2) for m in download_measurements]}"
        ))
        
        status = "PASS" if passed else "FAIL"
        print(f"\n  Result: {status}", file=sys.stderr)
        print(f"  Average: {avg_download:.2f} Kbps (expected: {download_limit} Kbps)", file=sys.stderr)
        print(f"  Deviation: {deviation:+.2f}%", file=sys.stderr)
    
    return results


def main():
    parser = argparse.ArgumentParser(description="Rate Limit Validator")
    parser.add_argument("server_ip", help="Server IP address")
    parser.add_argument("--upload-limit", type=float, default=0, help="Expected upload limit in Kbps")
    parser.add_argument("--download-limit", type=float, default=0, help="Expected download limit in Kbps")
    parser.add_argument("--duration", type=int, default=10, help="Test duration per iteration")
    parser.add_argument("--tolerance", type=float, default=25, help="Tolerance percentage")
    parser.add_argument("--iterations", type=int, default=3, help="Number of test iterations")
    parser.add_argument("--json", action="store_true", help="JSON output")
    
    args = parser.parse_args()
    
    if not shutil.which("iperf3"):
        print("ERROR: iperf3 not found", file=sys.stderr)
        sys.exit(1)
    
    if args.upload_limit == 0 and args.download_limit == 0:
        print("ERROR: Must specify at least one of --upload-limit or --download-limit", file=sys.stderr)
        sys.exit(1)
    
    print(f"\n{'#'*60}", file=sys.stderr)
    print(f"# Rate Limit Validation Test", file=sys.stderr)
    print(f"# Server: {args.server_ip}", file=sys.stderr)
    print(f"# Upload Limit: {args.upload_limit} Kbps", file=sys.stderr)
    print(f"# Download Limit: {args.download_limit} Kbps", file=sys.stderr)
    print(f"# Tolerance: {args.tolerance}%", file=sys.stderr)
    print(f"# Duration: {args.duration}s x {args.iterations} iterations", file=sys.stderr)
    print(f"{'#'*60}", file=sys.stderr)
    
    results = run_test_suite(
        args.server_ip,
        args.upload_limit,
        args.download_limit,
        args.duration,
        args.tolerance,
        args.iterations
    )
    
    # Summary
    all_passed = all(r.passed for r in results)
    
    print(f"\n{'='*60}", file=sys.stderr)
    print(f"SUMMARY", file=sys.stderr)
    print(f"{'='*60}", file=sys.stderr)
    
    for r in results:
        status = "PASS" if r.passed else "FAIL"
        print(f"  {r.test_name}: {status} ({r.measured_kbps:.2f}/{r.expected_kbps:.2f} Kbps, {r.deviation_percent:+.2f}%)", file=sys.stderr)
    
    print(f"\nOverall: {'PASS' if all_passed else 'FAIL'}", file=sys.stderr)
    
    # Output
    if args.json:
        output = {
            "passed": all_passed,
            "tests": [asdict(r) for r in results],
            "config": {
                "server_ip": args.server_ip,
                "upload_limit_kbps": args.upload_limit,
                "download_limit_kbps": args.download_limit,
                "tolerance_percent": args.tolerance,
                "duration_seconds": args.duration,
                "iterations": args.iterations
            }
        }
        print(json.dumps(output, indent=2))
    else:
        print("\nRATE_VALIDATION_RESULTS")
        print(f"OVERALL_PASSED={str(all_passed).lower()}")
        for r in results:
            name = r.test_name.replace(" ", "_").upper()
            print(f"{name}_PASSED={str(r.passed).lower()}")
            print(f"{name}_EXPECTED={r.expected_kbps}")
            print(f"{name}_MEASURED={r.measured_kbps}")
            print(f"{name}_DEVIATION={r.deviation_percent}")
    
    sys.exit(0 if all_passed else 1)


if __name__ == "__main__":
    main()
