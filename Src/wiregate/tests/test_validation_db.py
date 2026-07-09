"""Unit tests for wiregate.modules.DataBase.Validation.

SQL-identifier validators (SQL-injection guards for dynamically built table /
column names) and the shared serialise / deserialise / timestamp-coercion
helpers used by every DB backend.  Pure functions — no DB connection needed.
"""

from __future__ import annotations

from datetime import datetime

import pytest

from wiregate.modules.DataBase.Validation import (
    validate_table_name,
    validate_column_name,
    db_parse_timestamp,
    db_serialize_data,
    db_deserialize_data,
    db_coerce_query_params,
    SYSTEM_TABLES,
    MAX_TABLE_NAME_LENGTH,
)


class TestValidateTableName:
    def test_system_table_allowed(self):
        for name in SYSTEM_TABLES:
            assert validate_table_name(name) == name

    def test_configuration_name_allowed(self):
        assert validate_table_name("ADMINS") == "ADMINS"
        assert validate_table_name("ADMINS_transfer") == "ADMINS_transfer"

    def test_empty_rejected(self):
        with pytest.raises(ValueError):
            validate_table_name("")

    def test_injection_rejected(self):
        for bad in ["users; DROP TABLE x", "a-b", "1abc", "a b", "a'b", "a`b"]:
            with pytest.raises(ValueError):
                validate_table_name(bad)

    def test_too_long_rejected(self):
        with pytest.raises(ValueError):
            validate_table_name("A" * (MAX_TABLE_NAME_LENGTH + 1))


class TestValidateColumnName:
    def test_valid(self):
        assert validate_column_name("id") == "id"
        assert validate_column_name("_private") == "_private"
        assert validate_column_name("Col_1") == "Col_1"

    def test_empty_rejected(self):
        with pytest.raises(ValueError):
            validate_column_name("")

    def test_injection_rejected(self):
        for bad in ["1col", "a-b", "a b", "col; SELECT"]:
            with pytest.raises(ValueError):
                validate_column_name(bad)


class TestTimestampParsing:
    def test_parses_full_datetime(self):
        parsed = db_parse_timestamp("2025-01-02 03:04:05")
        assert isinstance(parsed, datetime)
        assert (parsed.year, parsed.month, parsed.day) == (2025, 1, 2)
        assert (parsed.hour, parsed.minute, parsed.second) == (3, 4, 5)

    def test_parses_date_only(self):
        parsed = db_parse_timestamp("2025-01-02")
        assert isinstance(parsed, datetime)
        assert (parsed.year, parsed.month, parsed.day) == (2025, 1, 2)

    def test_passthrough_datetime(self):
        now = datetime(2025, 5, 6, 7, 8, 9)
        assert db_parse_timestamp(now) is now

    def test_passthrough_none(self):
        assert db_parse_timestamp(None) is None

    def test_unparseable_string_returned_verbatim(self):
        assert db_parse_timestamp("not a date") == "not a date"

    def test_non_string_returned_verbatim(self):
        assert db_parse_timestamp(12345) == 12345


class TestSerialiseRoundTrip:
    def test_traffic_list_serialised_to_json(self):
        out = db_serialize_data({"traffic": [1, 2, 3]})
        assert isinstance(out["traffic"], str)
        assert out["traffic"] == "[1, 2, 3]"

    def test_serialise_does_not_mutate_input(self):
        src = {"traffic": [1, 2, 3]}
        db_serialize_data(src)
        assert src["traffic"] == [1, 2, 3]

    def test_timestamp_field_coerced(self):
        out = db_serialize_data({"CreationDate": "2025-01-02 03:04:05"})
        assert isinstance(out["CreationDate"], datetime)

    def test_deserialise_json_back_to_list(self):
        out = db_deserialize_data({"traffic": "[4, 5, 6]"})
        assert out["traffic"] == [4, 5, 6]

    def test_deserialise_bad_json_becomes_empty_list(self):
        out = db_deserialize_data({"traffic": "not-json"})
        assert out["traffic"] == []

    def test_round_trip(self):
        original = {"traffic": [7, 8, 9]}
        serialised = db_serialize_data(original)
        restored = db_deserialize_data(serialised)
        assert restored["traffic"] == [7, 8, 9]


class TestCoerceQueryParams:
    def test_empty_params_passthrough(self):
        assert db_coerce_query_params(()) == ()
        assert db_coerce_query_params(None) is None

    def test_timestamp_string_coerced(self):
        out = db_coerce_query_params(("2025-01-02 03:04:05", "plain", 42))
        assert isinstance(out[0], datetime)
        assert out[1] == "plain"
        assert out[2] == 42
