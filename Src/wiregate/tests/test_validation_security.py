"""Unit tests for wiregate.modules.Security.Validation.

Pure security-critical input validators: path-traversal guards, filename
extension blocking, IP/port parsing, password policy, open-redirect prevention
and header/input sanitisation.  No live stack, DB or network required.
"""

from __future__ import annotations

import os
import pytest

from wiregate.modules.Security.Validation import (
    validate_path,
    resolve_under,
    validate_filename,
    validate_ip_address,
    validate_port,
    validate_password_policy,
    validate_redirect_url,
    sanitize_input,
    sanitize_for_header,
)


class TestValidatePath:
    def test_plain_relative_path_ok(self):
        ok, value = validate_path("configs/wg0.conf")
        assert ok is True
        assert value == "configs/wg0.conf"

    def test_empty_path_rejected(self):
        ok, msg = validate_path("")
        assert ok is False
        assert "Empty" in msg

    def test_dotdot_traversal_rejected(self):
        ok, msg = validate_path("../../etc/passwd")
        assert ok is False
        assert "traversal" in msg.lower()

    def test_url_encoded_traversal_rejected(self):
        ok, msg = validate_path("%2e%2e%2fetc/passwd")
        assert ok is False
        assert "traversal" in msg.lower()

    def test_escape_from_base_dir_rejected(self):
        # normpath collapses to an absolute-ish escape; must stay under base.
        ok, _ = validate_path("sub/../../secret", base_path="/srv/app")
        assert ok is False

    def test_inside_base_dir_ok(self):
        ok, value = validate_path("sub/file.conf", base_path="/srv/app")
        assert ok is True
        assert value


class TestResolveUnder:
    def test_happy_path(self, tmp_path):
        base = tmp_path / "configs"
        base.mkdir()
        resolved = resolve_under(str(base), "wg0.conf")
        assert resolved == os.path.realpath(base / "wg0.conf")

    def test_nested_ok(self, tmp_path):
        base = tmp_path / "configs"
        (base / "sub").mkdir(parents=True)
        resolved = resolve_under(str(base), "sub", "a.conf")
        assert resolved.endswith(os.path.join("sub", "a.conf"))
        assert resolved.startswith(os.path.realpath(base) + os.sep)

    def test_escape_rejected(self, tmp_path):
        base = tmp_path / "configs"
        base.mkdir()
        with pytest.raises(ValueError, match="outside"):
            resolve_under(str(base), "..", "etc", "passwd")

    def test_empty_base_rejected(self):
        with pytest.raises(ValueError, match="Empty"):
            resolve_under("", "x")


class TestValidateFilename:
    def test_simple_name_ok(self):
        ok, value = validate_filename("backup_2025.conf")
        assert ok is True
        assert value == "backup_2025.conf"

    def test_empty_rejected(self):
        ok, _ = validate_filename("")
        assert ok is False

    def test_dangerous_char_rejected(self):
        for bad in ["a<b", "a>b", 'a"b', "a|b", "a?b", "a*b", "a\x00b"]:
            ok, _ = validate_filename(bad)
            assert ok is False, bad

    def test_dangerous_extension_rejected(self):
        for bad in ["evil.exe", "script.sh", "payload.php", "x.JS"]:
            ok, _ = validate_filename(bad)
            assert ok is False, bad

    def test_too_long_rejected(self):
        ok, _ = validate_filename("a" * 256 + ".txt")
        assert ok is False


class TestValidateIpAddress:
    def test_valid_ipv4(self):
        assert validate_ip_address("10.0.0.1") is True

    def test_valid_ipv6(self):
        assert validate_ip_address("2001:db8:abc::9") is True

    def test_invalid(self):
        assert validate_ip_address("999.1.1.1") is False
        assert validate_ip_address("not-an-ip") is False
        assert validate_ip_address("10.0.0.0/24") is False  # network, not address


class TestValidatePort:
    def test_valid_bounds(self):
        assert validate_port("1") is True
        assert validate_port("65535") is True
        assert validate_port("6060") is True

    def test_invalid(self):
        assert validate_port("0") is False
        assert validate_port("65536") is False
        assert validate_port("-1") is False
        assert validate_port("abc") is False
        assert validate_port(None) is False


class TestPasswordPolicy:
    def test_strong_password_ok(self):
        ok, msg = validate_password_policy("Str0ngPass")
        assert ok is True
        assert msg == ""

    def test_empty_rejected(self):
        ok, _ = validate_password_policy("")
        assert ok is False

    def test_too_short_rejected(self):
        ok, msg = validate_password_policy("Ab1")
        assert ok is False
        assert "8 characters" in msg

    def test_common_password_rejected(self):
        ok, msg = validate_password_policy("password123")
        assert ok is False
        assert "common" in msg.lower()

    def test_letters_only_rejected(self):
        ok, msg = validate_password_policy("onlyletters")
        assert ok is False
        assert "letter and one number" in msg

    def test_digits_only_rejected(self):
        ok, _ = validate_password_policy("1234567890000")
        assert ok is False


class TestRedirectUrl:
    def test_relative_ok(self):
        ok, _ = validate_redirect_url("/dashboard")
        assert ok is True

    def test_relative_traversal_rejected(self):
        ok, _ = validate_redirect_url("../../etc")
        assert ok is False

    def test_empty_rejected(self):
        ok, _ = validate_redirect_url("")
        assert ok is False

    def test_disallowed_domain_rejected(self):
        ok, _ = validate_redirect_url("https://evil.example/x", allowed_domains=["wiregate.local"])
        assert ok is False

    def test_allowed_domain_ok(self):
        ok, _ = validate_redirect_url("https://wiregate.local/app", allowed_domains=["wiregate.local"])
        assert ok is True

    def test_allowed_subdomain_ok(self):
        ok, _ = validate_redirect_url("https://vpn.wiregate.local/app", allowed_domains=["wiregate.local"])
        assert ok is True


class TestSanitisers:
    def test_sanitize_input_strips_crlf(self):
        assert "\r" not in sanitize_input("a\r\nb")
        assert "\n" not in sanitize_input("a\r\nb")

    def test_sanitize_input_truncates(self):
        assert len(sanitize_input("x" * 5000, max_length=100)) <= 100

    def test_sanitize_input_empty(self):
        assert sanitize_input("") == ""

    def test_sanitize_for_header_blocks_crlf_injection(self):
        out = sanitize_for_header("value\r\nSet-Cookie: evil=1")
        assert "\r" not in out
        assert "\n" not in out
        assert "Set-Cookie" in out  # payload text remains, but not the CRLF
