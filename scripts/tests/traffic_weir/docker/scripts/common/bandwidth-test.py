#!/usr/bin/env python3
"""
Enhanced bandwidth test for traffic-weir rate limiting validation
Supports iperf3 for internal tests and measures against expected limits

Usage: bandwidth-test.py <server_ip> [options]

Options:
    --duration <seconds>    Test duration (default: 10)
    --direction <dir>       Test direction: upload, download, or both (default: both)
    --expected-upload <kbps>    Expected upload rate in Kbps for validation
    --expected-download <kbps>  Expected download rate in Kbps for validation
    --tolerance <percent>   Acceptable deviation from expected rate (default: 25)
    --parallel <streams>    Number of parallel streams (default: 1)
    --json                  Output JSON format
"""

import sys
import os
import subprocess
import json
import time
import argparse
import shutil
from dataclasses import dataclass
from typing import Optional, Tuple


@dataclass
class BandwidthResult:
    upload_kbps: float = 0.0
    download_kbps: float = 0.0
    upload_mbps: float = 0.0
    download_mbps: float = 0.0
    status: str = "Unknown"
    upload_validated: Optional[bool] = None
    download_validated: Optional[bool] = None
    error: Optional[str] = None


def run_iperf3(server_ip: str, duration: int, reverse: bool = False, parallel: int = 1) -> Tuple[float, str]:
    """Run iperf3 test and return bits per second"""
    
    cmd = ["iperf3", "-c", server_ip, "-t", str(duration), "-J", "-P", str(parallel)]
    if reverse:
        cmd.append("-R")
    
    try:
        result = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=duration + 30
        )
        
        if result.returncode != 0:
            return 0.0, f"iperf3 failed: {result.stderr}"
        
        data = json.loads(result.stdout)
        
        # Extract bits per second
        if reverse:
            bps = data.get("end", {}).get("sum_received", {}).get("bits_per_second", 0)
        else:
            bps = data.get("end", {}).get("sum_sent", {}).get("bits_per_second", 0)
        
        return bps, ""
        
    except subprocess.TimeoutExpired:
        return 0.0, "iperf3 timed out"
    except json.JSONDecodeError as e:
        return 0.0, f"Failed to parse iperf3 output: {e}"
    except Exception as e:
        return 0.0, f"iperf3 error: {e}"


def validate_rate(measured_kbps: float, expected_kbps: float, tolerance_percent: float) -> bool:
    """Check if measured rate is within tolerance of expected rate"""
    if expected_kbps <= 0:
        return True  # No expected rate set
    
    lower = expected_kbps * (1 - tolerance_percent / 100)
    upper = expected_kbps * (1 + tolerance_percent / 100)
    
    return lower <= measured_kbps <= upper


def main():
    parser = argparse.ArgumentParser(description="Bandwidth test for traffic-weir")
    parser.add_argument("server_ip", help="Server IP address")
    parser.add_argument("--duration", type=int, default=10, help="Test duration in seconds")
    parser.add_argument("--direction", choices=["upload", "download", "both"], default="both")
    parser.add_argument("--expected-upload", type=float, default=0, help="Expected upload rate in Kbps")
    parser.add_argument("--expected-download", type=float, default=0, help="Expected download rate in Kbps")
    parser.add_argument("--tolerance", type=float, default=25, help="Tolerance percentage")
    parser.add_argument("--parallel", type=int, default=1, help="Parallel streams")
    parser.add_argument("--json", action="store_true", help="JSON output")
    
    args = parser.parse_args()
    
    # Verify iperf3 is available
    if not shutil.which("iperf3"):
        print("ERROR: iperf3 not found", file=sys.stderr)
        sys.exit(1)
    
    result = BandwidthResult()
    
    print(f"Starting bandwidth test to {args.server_ip}", file=sys.stderr)
    print(f"Duration: {args.duration}s, Direction: {args.direction}", file=sys.stderr)
    
    # Upload test (client -> server)
    if args.direction in ["upload", "both"]:
        print(f"\nTesting upload bandwidth...", file=sys.stderr)
        bps, error = run_iperf3(args.server_ip, args.duration, reverse=False, parallel=args.parallel)
        
        if error:
            print(f"Upload error: {error}", file=sys.stderr)
            result.error = error
        else:
            result.upload_kbps = bps / 1000
            result.upload_mbps = bps / 1_000_000
            print(f"Upload: {result.upload_mbps:.2f} Mbps ({result.upload_kbps:.2f} Kbps)", file=sys.stderr)
            
            if args.expected_upload > 0:
                result.upload_validated = validate_rate(
                    result.upload_kbps, args.expected_upload, args.tolerance
                )
                status = "PASS" if result.upload_validated else "FAIL"
                print(f"Upload validation: {status} (expected: {args.expected_upload} Kbps, tolerance: {args.tolerance}%)", file=sys.stderr)
    
    # Small pause between tests
    if args.direction == "both":
        time.sleep(1)
    
    # Download test (server -> client)
    if args.direction in ["download", "both"]:
        print(f"\nTesting download bandwidth...", file=sys.stderr)
        bps, error = run_iperf3(args.server_ip, args.duration, reverse=True, parallel=args.parallel)
        
        if error:
            print(f"Download error: {error}", file=sys.stderr)
            result.error = error
        else:
            result.download_kbps = bps / 1000
            result.download_mbps = bps / 1_000_000
            print(f"Download: {result.download_mbps:.2f} Mbps ({result.download_kbps:.2f} Kbps)", file=sys.stderr)
            
            if args.expected_download > 0:
                result.download_validated = validate_rate(
                    result.download_kbps, args.expected_download, args.tolerance
                )
                status = "PASS" if result.download_validated else "FAIL"
                print(f"Download validation: {status} (expected: {args.expected_download} Kbps, tolerance: {args.tolerance}%)", file=sys.stderr)
    
    # Determine overall status
    if result.upload_kbps > 0 or result.download_kbps > 0:
        if args.direction == "both" and (result.upload_kbps == 0 or result.download_kbps == 0):
            result.status = "Partial"
        else:
            result.status = "Success"
            
            # Check validations
            if result.upload_validated is False or result.download_validated is False:
                result.status = "Failed Validation"
    else:
        result.status = "Failed"
    
    # Output results
    if args.json:
        output = {
            "upload_kbps": round(result.upload_kbps, 2),
            "download_kbps": round(result.download_kbps, 2),
            "upload_mbps": round(result.upload_mbps, 2),
            "download_mbps": round(result.download_mbps, 2),
            "status": result.status,
            "upload_validated": result.upload_validated,
            "download_validated": result.download_validated,
            "error": result.error
        }
        print(json.dumps(output, indent=2))
    else:
        print("\n" + "=" * 50)
        print("BANDWIDTH_TEST_RESULTS")
        print(f"UPLOAD_KBPS={result.upload_kbps:.2f}")
        print(f"DOWNLOAD_KBPS={result.download_kbps:.2f}")
        print(f"UPLOAD_MBPS={result.upload_mbps:.2f}")
        print(f"DOWNLOAD_MBPS={result.download_mbps:.2f}")
        print(f"STATUS={result.status}")
        if result.upload_validated is not None:
            print(f"UPLOAD_VALIDATED={str(result.upload_validated).lower()}")
        if result.download_validated is not None:
            print(f"DOWNLOAD_VALIDATED={str(result.download_validated).lower()}")
    
    # Exit with error if validation failed
    if result.upload_validated is False or result.download_validated is False:
        sys.exit(1)
    elif result.status == "Failed":
        sys.exit(2)
    
    sys.exit(0)


if __name__ == "__main__":
    main()
