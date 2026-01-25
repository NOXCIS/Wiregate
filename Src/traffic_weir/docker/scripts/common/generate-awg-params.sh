#!/bin/bash
# Generate AmneziaWG obfuscation parameters
# Usage: generate-awg-params.sh <output_file>
# Parameters are deterministically generated or randomly generated

set -e

OUTPUT_FILE="${1:-/wg-keys/awg-params.env}"

# Check if params already exist
if [ -f "$OUTPUT_FILE" ]; then
    echo "AWG params already exist at $OUTPUT_FILE"
    cat "$OUTPUT_FILE"
    exit 0
fi

echo "Generating AmneziaWG obfuscation parameters..."

# Generate random parameters within valid ranges
# Jc: Junk packet count (0-128)
AWG_JC=$((RANDOM % 10 + 3))

# Jmin/Jmax: Junk packet size range (0-1280)
AWG_JMIN=$((RANDOM % 100 + 50))
AWG_JMAX=$((RANDOM % 500 + 500))

# Ensure Jmin < Jmax
if [ $AWG_JMIN -gt $AWG_JMAX ]; then
    TEMP=$AWG_JMIN
    AWG_JMIN=$AWG_JMAX
    AWG_JMAX=$TEMP
fi

# S1/S2: Init packet magic header (0-2147483647)
AWG_S1=$((RANDOM % 150 + 15))
AWG_S2=$((RANDOM % 150 + 15))

# H1-H4: Hash parameters (1-2147483647)
AWG_H1=$((RANDOM * RANDOM + 5))
AWG_H2=$((RANDOM * RANDOM + 5))
AWG_H3=$((RANDOM * RANDOM + 5))
AWG_H4=$((RANDOM * RANDOM + 5))

# Ensure H values are positive
AWG_H1=$((AWG_H1 < 0 ? -AWG_H1 : AWG_H1))
AWG_H2=$((AWG_H2 < 0 ? -AWG_H2 : AWG_H2))
AWG_H3=$((AWG_H3 < 0 ? -AWG_H3 : AWG_H3))
AWG_H4=$((AWG_H4 < 0 ? -AWG_H4 : AWG_H4))

# Minimum values
AWG_H1=$((AWG_H1 < 5 ? 5 : AWG_H1))
AWG_H2=$((AWG_H2 < 5 ? 5 : AWG_H2))
AWG_H3=$((AWG_H3 < 5 ? 5 : AWG_H3))
AWG_H4=$((AWG_H4 < 5 ? 5 : AWG_H4))

# Write to file
cat > "$OUTPUT_FILE" << EOF
# AmneziaWG Obfuscation Parameters
# Generated: $(date -Iseconds)
AWG_JC=${AWG_JC}
AWG_JMIN=${AWG_JMIN}
AWG_JMAX=${AWG_JMAX}
AWG_S1=${AWG_S1}
AWG_S2=${AWG_S2}
AWG_H1=${AWG_H1}
AWG_H2=${AWG_H2}
AWG_H3=${AWG_H3}
AWG_H4=${AWG_H4}
EOF

chmod 644 "$OUTPUT_FILE"

echo "AWG parameters saved to $OUTPUT_FILE:"
cat "$OUTPUT_FILE"
