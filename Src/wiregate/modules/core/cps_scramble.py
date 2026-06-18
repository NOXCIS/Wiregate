"""CPS pattern scrambling for interface/peer obfuscation."""
import hashlib
import logging
import random
import re

logger = logging.getLogger('wiregate')

# AmneziaWG MTU / netlink practical limit for a single I-parameter payload.
CPS_MAX_PAYLOAD_BYTES = 1200

_HEX_BLOB_RE = re.compile(r'(<b\s+0x)([0-9a-fA-F]+)(>)', re.IGNORECASE)
_RANDOM_TAG_RE = re.compile(r'<(r|rc|rd)\s+(\d+)>', re.IGNORECASE)


def cps_payload_byte_size(pattern: str) -> int:
    if not pattern or not pattern.strip():
        return 0
    total = sum(len(m.group(2)) // 2 for m in _HEX_BLOB_RE.finditer(pattern))
    total += sum(int(m.group(2)) for m in _RANDOM_TAG_RE.finditer(pattern))
    total += len(re.findall(r'<t>', pattern, flags=re.IGNORECASE)) * 4
    total += len(re.findall(r'<c>', pattern, flags=re.IGNORECASE)) * 4
    return total


def fit_cps_pattern(pattern: str, max_bytes: int = CPS_MAX_PAYLOAD_BYTES) -> str:
    """Truncate oversized CPS hex blobs so I1-I5 fit netlink/MTU limits."""
    if not pattern or not pattern.strip():
        return pattern
    if cps_payload_byte_size(pattern) <= max_bytes:
        return pattern

    result = pattern
    for _ in range(256):
        if cps_payload_byte_size(result) <= max_bytes:
            break
        blobs = list(_HEX_BLOB_RE.finditer(result))
        if blobs:
            match = max(blobs, key=lambda m: len(m.group(2)))
            hex_val = match.group(2)
            over = cps_payload_byte_size(result) - max_bytes
            keep_bytes = max(1, (len(hex_val) // 2) - over)
            new_hex = hex_val[: keep_bytes * 2]
            if len(new_hex) < 2:
                new_hex = hex_val[:2]
            result = result[: match.start(2)] + new_hex + result[match.end(2) :]
            continue
        random_match = max(
            _RANDOM_TAG_RE.finditer(result),
            key=lambda m: int(m.group(2)),
            default=None,
        )
        if random_match is None:
            break
        over = cps_payload_byte_size(result) - max_bytes
        new_len = max(1, int(random_match.group(2)) - over)
        result = (
            result[: random_match.start(2)]
            + str(new_len)
            + result[random_match.end(2) :]
        )
    return result


def scramble_cps_pattern(pattern: str, seed: str) -> str:
    """
    Scramble a CPS pattern to create variation for interface/peer obfuscation.
    Uses seed for deterministic but different scrambling.
    
    Args:
        pattern: Original CPS pattern (e.g., "<b 0x474554><c><r 16>")
        seed: Seed for deterministic randomization
    
    Returns:
        Scrambled CPS pattern with modified lengths and optional tags
    """
    if not pattern or not pattern.strip():
        return pattern
    
    # Generate deterministic random values based on seed
    seed_hash = hashlib.sha256(seed.encode()).digest()
    seed_int = int.from_bytes(seed_hash[:8], 'big')
    
    # Use seed for random operations
    import random
    rng = random.Random(seed_int)
    
    try:
        # Parse existing tags
        tags = re.findall(r'<(b\s+0x[0-9a-fA-F]+|c|t|r\s+\d+|rc\s+\d+|rd\s+\d+)>', pattern)
        
        if not tags:
            return fit_cps_pattern(pattern)
        
        scrambled_tags = []
        for tag in tags:
            tag_content = tag.strip()
            
            # Handle <b 0x...> - modify hex value to ensure uniqueness
            if tag_content.startswith('b 0x'):
                hex_val = tag_content[4:]
                if len(hex_val) >= 2:
                    # Always modify hex value based on seed to ensure different patterns
                    # For large hex blobs, modify multiple bytes at random positions
                    hex_bytes = [hex_val[i:i+2] for i in range(0, len(hex_val), 2)]
                    
                    # Determine how many bytes to modify (10-30% of bytes, min 1, max 10)
                    num_bytes_to_modify = max(1, min(10, max(1, len(hex_bytes) // 10)))
                    if num_bytes_to_modify == 0:
                        num_bytes_to_modify = 1
                    
                    # Get random positions to modify (deterministic based on seed)
                    positions_to_modify = set()
                    while len(positions_to_modify) < num_bytes_to_modify and len(positions_to_modify) < len(hex_bytes):
                        pos = rng.randint(0, len(hex_bytes) - 1)
                        positions_to_modify.add(pos)
                    
                    # Modify bytes at selected positions
                    for pos in positions_to_modify:
                        # Modify byte to a random value (deterministic based on seed)
                        new_byte = format(rng.randint(0, 255), '02x')
                        hex_bytes[pos] = new_byte
                    
                    new_hex = ''.join(hex_bytes)
                    scrambled_tags.append(f'<b 0x{new_hex}>')
                else:
                    scrambled_tags.append(f'<{tag_content}>')
            
            # Handle <c> and <t> - keep them
            elif tag_content in ['c', 't']:
                scrambled_tags.append(f'<{tag_content}>')
            
            # Handle <r N>, <rc N>, <rd N> - modify length ±25%
            elif tag_content.startswith('r ') or tag_content.startswith('rc ') or tag_content.startswith('rd '):
                parts = tag_content.split()
                if len(parts) == 2:
                    try:
                        length = int(parts[1])
                        # Modify length by ±25% (min 1, max 1000)
                        variation = int(length * 0.25)
                        new_length = max(1, min(1000, length + rng.randint(-variation, variation)))
                        scrambled_tags.append(f'<{parts[0]} {new_length}>')
                    except ValueError:
                        scrambled_tags.append(f'<{tag_content}>')
                else:
                    scrambled_tags.append(f'<{tag_content}>')
            else:
                scrambled_tags.append(f'<{tag_content}>')
        
        # 30% chance to add an extra random tag at the end
        if rng.random() < 0.3:
            extra_tag_type = rng.choice(['r', 'rc', 'rd'])
            extra_length = rng.randint(8, 32)
            scrambled_tags.append(f'<{extra_tag_type} {extra_length}>')
        
        return fit_cps_pattern(''.join(scrambled_tags))
    
    except Exception as e:
        logger.debug(f"Failed to scramble CPS pattern, using original: {e}")
        return fit_cps_pattern(pattern)
