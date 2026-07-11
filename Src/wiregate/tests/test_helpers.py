"""Unit tests for the pure helpers in wiregate.modules.Utilities.Helpers.

Covers the boolean coercion, regex matcher, IP/CIDR/DNS validators, CPS format
validation (invalid paths only, so the CpsScramble dependency is never
imported) and the FastAPI response-object shim.  Command-execution helpers
(GenerateWireguardPublicKey etc.) are intentionally NOT tested here — they
shell out and belong to the live API suites.
"""

from __future__ import annotations

from wiregate.modules.Utilities.Helpers import (
    strToBool,
    StringToBoolean,
    RegexMatch,
    ValidateIPAddresses,
    ValidateIPAddressesWithRange,
    ValidateDNSAddress,
    ValidateCPSFormat,
    ResponseObject,
    convert_response_object_to_dict,
)


class TestBooleanCoercion:
    def test_truthy(self):
        for v in ["yes", "true", "t", "1", "TRUE", "Yes"]:
            assert strToBool(v) is True, v

    def test_falsy(self):
        for v in ["no", "false", "f", "0", ""]:
            assert strToBool(v) is False, v

    def test_string_to_boolean_strips_spaces(self):
        assert StringToBoolean("  True  ") is True
        assert StringToBoolean("t r u e") is True  # spaces removed -> "true"
        assert StringToBoolean("nope") is False


class TestRegexMatch:
    def test_match(self):
        assert RegexMatch(r"\d+", "abc123") is True

    def test_no_match(self):
        assert RegexMatch(r"\d+", "abcdef") is False


class TestIpValidators:
    def test_addresses_ok(self):
        assert ValidateIPAddresses("10.0.0.1, 10.0.0.2") is True
        assert ValidateIPAddresses("2001:db8::1") is True

    def test_addresses_reject_cidr(self):
        # ip_address rejects networks with a prefix.
        assert ValidateIPAddresses("10.0.0.0/24") is False

    def test_addresses_reject_garbage(self):
        assert ValidateIPAddresses("not-an-ip") is False

    def test_ranges_ok(self):
        assert ValidateIPAddressesWithRange("10.0.0.0/24, 192.168.1.0/24") is True
        assert ValidateIPAddressesWithRange("10.0.0.5") is True  # host is a valid /32 network

    def test_ranges_reject_garbage(self):
        assert ValidateIPAddressesWithRange("10.0.0.0/33") is False
        assert ValidateIPAddressesWithRange("banana") is False
        assert ValidateIPAddressesWithRange("10.88.1.1/24") is True
        assert ValidateIPAddressesWithRange("10.0.0.1/24 | nc evil 4444") is False


class TestDnsValidator:
    def test_ip_dns_ok(self):
        ok, _ = ValidateDNSAddress("1.1.1.1, 8.8.8.8")
        assert ok is True

    def test_hostname_dns_ok(self):
        ok, _ = ValidateDNSAddress("dns.example.com")
        assert ok is True

    def test_invalid_dns_rejected(self):
        ok, msg = ValidateDNSAddress("not a dns!!")
        assert ok is False
        assert msg


class TestCpsFormatValidation:
    def test_empty_is_valid(self):
        ok, err = ValidateCPSFormat("")
        assert ok is True
        assert err is None

    def test_whitespace_is_valid(self):
        ok, _ = ValidateCPSFormat("   ")
        assert ok is True

    def test_plain_garbage_rejected(self):
        # No angle brackets and not raw hex -> returned as-is, then regex fails.
        ok, msg = ValidateCPSFormat("just-some-text")
        assert ok is False
        assert "Invalid CPS format" in msg


class TestResponseObject:
    def test_defaults(self):
        obj = ResponseObject()
        assert obj == {"status": True, "message": None, "data": None}

    def test_with_values(self):
        obj = ResponseObject(status=False, message="nope", data={"x": 1})
        assert obj["status"] is False
        assert obj["message"] == "nope"
        assert obj["data"] == {"x": 1}

    def test_convert_dict_passthrough(self):
        d = {"status": True, "message": None, "data": None}
        assert convert_response_object_to_dict(d) is d

    def test_convert_non_dict_fallback(self):
        out = convert_response_object_to_dict(object())
        assert out["status"] is False
