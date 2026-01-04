package tunnel

import (
	"crypto/rand"
	"encoding/binary"
	"fmt"
	"io"
	"sync/atomic"
	"time"

	"github.com/AdguardTeam/golibs/log"
)

// MaxMessageLength is the maximum length that is safe to use.
// Increased to 1820 to accommodate AmneziaWG obfuscation overhead
// (junk packets, magic headers) that can push packets beyond 1320 bytes.
// TODO(ameshkov): Make it configurable.
const MaxMessageLength = 1820

// MinMessageLength is the minimum message size. If the message is smaller, it
// will be padded with random bytes.
// NOTE: Set to 0 for AmneziaWG to avoid interfering with anti-detection
// mechanisms that carefully control packet sizes. For vanilla WireGuard,
// a value like 100 can help with traffic analysis resistance, but AmneziaWG
// already implements sophisticated size-based obfuscation.
const MinMessageLength = 32

// MaxPaddingLength is the maximum size of a random padding that's added to
// every message.
const MaxPaddingLength = 256

// WireGuard packet type constants (first byte, little-endian uint32)
// WireGuard stores packet types as single-byte values in the first byte:
// 0x01 = handshake initiation, 0x02 = handshake response,
// 0x03 = cookie reply, 0x04 = transport data
// When read as little-endian uint32, these become 0x01, 0x02, 0x03, 0x04
const (
	wgTypeHandshakeInitiation = uint32(0x01)
	wgTypeHandshakeResponse   = uint32(0x02)
	wgTypeCookieReply         = uint32(0x03)
	wgTypeTransportData       = uint32(0x04)
)

// Junk packet statistics tracking
type junkPacketStats struct {
	count       int64
	lastLog     int64
	lastLogTime int64 // Unix timestamp in nanoseconds (atomic)
}

var (
	globalJunkStats = junkPacketStats{
		lastLogTime: time.Now().UnixNano(),
	}
	junkLogInterval  = 5 * time.Second // Log junk packet summary every 5 seconds
	junkLogThreshold = 10              // Log summary after 10 junk packets
)

// identifyPacketType attempts to identify the packet type from the first 4 bytes.
// Returns the packet type name and whether it's a valid WireGuard packet.
func identifyPacketType(data []byte) (packetType string, isValidWG bool) {
	if len(data) < 4 {
		return "too_short", false
	}

	// Read first 4 bytes as little-endian uint32 (WireGuard format)
	msgType := binary.LittleEndian.Uint32(data[:4])

	// Check for standard WireGuard types
	switch msgType {
	case wgTypeHandshakeInitiation:
		return "handshake_init", true
	case wgTypeHandshakeResponse:
		return "handshake_resp", true
	case wgTypeCookieReply:
		return "cookie_reply", true
	case wgTypeTransportData:
		return "transport_data", true
	default:
		// Could be AmneziaWG custom type (H1-H4) or junk packet
		// AmneziaWG types are typically large random values (5 to 2^31-1)
		// Junk packets are completely random
		if msgType >= 5 && msgType <= 0x7FFFFFFF {
			return fmt.Sprintf("awg_custom_0x%08X", msgType), true
		}
		return fmt.Sprintf("junk_0x%08X", msgType), false
	}
}

// logJunkPacketSummary logs a summary of junk packets if threshold is reached.
func logJunkPacketSummary() {
	now := time.Now()
	nowNano := now.UnixNano()
	count := atomic.LoadInt64(&globalJunkStats.count)
	lastLog := atomic.LoadInt64(&globalJunkStats.lastLog)
	lastLogTimeNano := atomic.LoadInt64(&globalJunkStats.lastLogTime)

	// Check if we should log a summary
	timeSinceLastLog := time.Duration(nowNano - lastLogTimeNano)
	if count >= int64(junkLogThreshold) && (count-lastLog >= int64(junkLogThreshold) || timeSinceLastLog >= junkLogInterval) {
		atomic.StoreInt64(&globalJunkStats.lastLog, count)
		atomic.StoreInt64(&globalJunkStats.lastLogTime, nowNano)
		log.Info("udptlspipe: AmneziaWG junk packets: %d received (expected with Jc>0, suppressing detailed logs)", count)
	}
}

// MsgReadWriter is a wrapper over io.ReadWriter that encodes messages written
// to and read from the base writer.
type MsgReadWriter struct {
	base io.ReadWriter
}

// NewMsgReadWriter creates a new instance of *MsgReadWriter.
func NewMsgReadWriter(base io.ReadWriter) (rw *MsgReadWriter) {
	return &MsgReadWriter{base: base}
}

// type check
var _ io.ReadWriter = (*MsgReadWriter)(nil)

// Read implements the io.ReadWriter interface for *MsgReadWriter.
func (rw *MsgReadWriter) Read(b []byte) (n int, err error) {
	// Read the main message (always goes first).
	msg, err := readPrefixed(rw.base)
	if err != nil {
		return 0, err
	}

	// Skip padding.
	_, err = readPrefixed(rw.base)
	if err != nil {
		return 0, err
	}

	if len(b) < len(msg) {
		return 0, fmt.Errorf("message length %d is greater than the buffer size %d", len(msg), len(b))
	}

	// Identify packet type for better logging
	packetType, isValidWG := identifyPacketType(msg)

	if isValidWG {
		// Log real WireGuard packets with useful context
		log.Debug("udptlspipe: Received WireGuard packet: type=%s len=%d", packetType, len(msg))
	} else {
		// Track junk packets but suppress individual logs
		atomic.AddInt64(&globalJunkStats.count, 1)
		// Only log at debug level
		log.Debug("udptlspipe: Received junk packet: type=%s len=%d (AmneziaWG anti-detection)", packetType, len(msg))
		// Log summary periodically
		logJunkPacketSummary()
	}

	copy(b[:len(msg)], msg)

	return len(msg), nil
}

// Write implements the io.ReadWriter interface for *MsgReadWriter.
func (rw *MsgReadWriter) Write(b []byte) (n int, err error) {
	// Identify packet type before sending
	packetType, isValidWG := identifyPacketType(b)

	if isValidWG {
		// Log real WireGuard packets being sent
		log.Debug("udptlspipe: Sending WireGuard packet: type=%s len=%d", packetType, len(b))
	} else {
		// Log junk packets at debug level only
		log.Debug("udptlspipe: Sending junk packet: type=%s len=%d (AmneziaWG anti-detection)", packetType, len(b))
	}

	// Create random padding to make it harder to understand what's inside
	// the tunnel.
	minLength := MinMessageLength - len(b)
	if minLength <= 0 {
		minLength = 1
	}
	maxLength := MaxPaddingLength
	if maxLength <= minLength {
		maxLength = minLength + 1
	}
	padding := createRandomPadding(minLength, maxLength)

	// Pack the message before sending it.
	msg := pack(b, padding)

	_, err = rw.base.Write(msg)

	if err != nil {
		return 0, err
	}

	return len(b), nil
}

// pack packs the message to be sent over the tunnel.
// Message looks like this:
//
// <2 bytes>: body length
// body
// <2 bytes>: padding length
// padding
func pack(b, padding []byte) (msg []byte) {
	msg = make([]byte, len(b)+len(padding)+4)

	binary.BigEndian.PutUint16(msg[:2], uint16(len(b)))
	copy(msg[2:], b)
	binary.BigEndian.PutUint16(msg[len(b)+2:len(b)+4], uint16(len(padding)))
	copy(msg[len(b)+4:], padding)

	return msg
}

// readPrefixed reads a 2-byte prefixed byte array from the reader.
func readPrefixed(r io.Reader) (b []byte, err error) {
	var length uint16
	err = binary.Read(r, binary.BigEndian, &length)
	if err != nil {
		return nil, err
	}

	if length > MaxMessageLength {
		// Warn the user that this may not work correctly.
		log.Error(
			"Warning: received message of length %d larger than %d, considering reducing the MTU",
			length,
			MaxMessageLength,
		)
	}

	b = make([]byte, length)
	_, err = io.ReadFull(r, b)

	return b, err
}

// createRandomPadding creates a random padding array.
func createRandomPadding(minLength int, maxLength int) (b []byte) {
	// Generate a random length for the slice between minLength and maxLength.
	lengthBuf := make([]byte, 1)
	_, err := rand.Read(lengthBuf)
	if err != nil {
		log.Fatalf("Failed to use crypto/rand: %v", err)
	}
	length := int(lengthBuf[0])

	// Ensure the length is within our desired range.
	length = (length % (maxLength - minLength)) + minLength

	// Create a slice of the random length.
	b = make([]byte, length)

	// Fill the slice with random bytes.
	_, err = rand.Read(b)
	if err != nil {
		log.Fatalf("Failed to use crypto/rand: %v", err)
	}

	return b
}
