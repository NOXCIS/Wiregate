package scheduler

import (
	"fmt"
	"os/exec"
	"strings"

	"traffic-weir/config"
	"traffic-weir/logger"
)

// RemoveFilter removes filters (both flower and u32) for the given peer (matched by allowed IP) on a device.
func RemoveFilter(dev, ip string) error {
	ipOnly := strings.Split(ip, "/")[0]
	protocol := "ip"
	matchType := "ip"

	if strings.Contains(ipOnly, ":") {
		protocol = "ipv6"
		matchType = "ip6"
	}

	// List all filters and find the ones matching our IP
	listCmd := exec.Command(config.TCPath, "filter", "show", "dev", dev, "parent", "1:")
	output, err := listCmd.CombinedOutput()
	if err != nil {
		return fmt.Errorf("failed to list filters on %s: %v", dev, err)
	}

	// Parse the output to find filter handles with type info
	filters := ParseFilterOutputWithInfo(string(output), ipOnly)
	logger.Logger.Printf("Found %d filters to remove on %s for IP %s", len(filters), dev, ipOnly)

	// Remove each matching filter by its handle, using the correct filter type syntax
	for _, filter := range filters {
		var cmd *exec.Cmd
		prio := filter.Priority
		if prio == "" {
			prio = "1"
		}

		if filter.Type == "flower" {
			// For flower filters, use flower-specific removal
			cmd = exec.Command(config.TCPath, "filter", "del", "dev", dev,
				"parent", "1:",
				"handle", filter.Handle, "prio", prio,
				"protocol", protocol, "flower")
		} else {
			// For u32 filters, use u32-specific removal
			cmd = exec.Command(config.TCPath, "filter", "del", "dev", dev,
				"parent", "1:",
				"handle", filter.Handle, "prio", prio,
				"protocol", protocol, "u32")
		}

		if output, err := cmd.CombinedOutput(); err != nil {
			logger.Logger.Printf("NOTE: Filter removal (handle %s, type %s) on %s returned: %v\nOutput: %s (usually safe to ignore)",
				filter.Handle, filter.Type, dev, err, string(output))
		} else {
			logger.Logger.Printf("Successfully removed %s filter handle %s on %s", filter.Type, filter.Handle, dev)
		}
	}

	// Also try generic removal by type (flower first, then u32) as fallback
	ipWithMask := ipOnly + "/32"
	if strings.Contains(ipOnly, ":") {
		ipWithMask = ipOnly + "/128"
	}

	// Try flower removal
	flowerCmd := exec.Command(config.TCPath, "filter", "del", "dev", dev,
		"parent", "1:", "protocol", protocol, "prio", "1", "flower")
	flowerCmd.Run() // Ignore errors

	// Try u32 removal
	u32Cmd := exec.Command(config.TCPath, "filter", "del", "dev", dev,
		"parent", "1:", "protocol", protocol, "prio", "1",
		"u32", "match", matchType, "dst", ipWithMask)
	u32Cmd.Run() // Ignore errors

	// If we're removing filters from the main interface, also clean up the corresponding IFB device
	if !strings.HasPrefix(dev, "ifb-") {
		ifbDev := fmt.Sprintf(config.IFBFormat, dev)
		if err := RemoveFilter(ifbDev, ip); err != nil {
			logger.Logger.Printf("NOTE: Error removing filter on IFB device %s: %v (usually safe to ignore)", ifbDev, err)
		}
	}

	return nil
}

// FilterInfo holds information about a parsed tc filter
type FilterInfo struct {
	Handle   string
	Type     string // "flower" or "u32"
	Priority string
}

// ParseFilterOutput parses the output of 'tc filter show' to find filter handles matching our IP
// Supports both flower and u32 filter formats:
// - Flower: "filter parent 1: protocol ip pref 1 flower chain 0 handle 0x1 classid 1:6612"
// - U32: "filter parent 1: protocol ip pref 1 u32 chain 0 fh 800::800 order 2048 ..."
func ParseFilterOutput(output, targetIP string) []string {
	var handles []string
	lines := strings.Split(output, "\n")

	var currentFilter FilterInfo
	var inFilterBlock bool

	for _, line := range lines {
		// Filter handle lines start with "filter"
		if strings.HasPrefix(line, "filter") {
			// Reset for new filter
			currentFilter = FilterInfo{}
			inFilterBlock = true

			parts := strings.Fields(line)

			// Detect filter type and extract handle
			for i, part := range parts {
				// Extract priority from "pref N" or "prio N"
				if (part == "pref" || part == "prio") && i+1 < len(parts) {
					currentFilter.Priority = parts[i+1]
				}

				// Detect flower filter - handle is after "handle" keyword
				if part == "flower" {
					currentFilter.Type = "flower"
				}
				if part == "handle" && i+1 < len(parts) {
					currentFilter.Handle = parts[i+1]
				}

				// Detect u32 filter - handle is after "fh" keyword
				if part == "u32" {
					currentFilter.Type = "u32"
				}
				if part == "fh" && i+1 < len(parts) {
					currentFilter.Handle = parts[i+1]
				}
			}

			// Check if this filter line itself contains our target IP (flower format)
			if strings.Contains(line, targetIP) && currentFilter.Handle != "" {
				handles = append(handles, currentFilter.Handle)
				inFilterBlock = false
				continue
			}
		}

		// Check continuation lines for target IP match (u32 format uses separate lines)
		if inFilterBlock && currentFilter.Handle != "" {
			if strings.Contains(line, "match "+targetIP) ||
				strings.Contains(line, "src "+targetIP) ||
				strings.Contains(line, "src_ip "+targetIP) ||
				strings.Contains(line, "dst "+targetIP) ||
				strings.Contains(line, "dst_ip "+targetIP) {
				handles = append(handles, currentFilter.Handle)
				inFilterBlock = false
			}
		}
	}

	return handles
}

// ParseFilterOutputWithInfo parses filter output and returns detailed filter info
func ParseFilterOutputWithInfo(output, targetIP string) []FilterInfo {
	var filters []FilterInfo
	lines := strings.Split(output, "\n")

	var currentFilter FilterInfo
	var inFilterBlock bool

	for _, line := range lines {
		if strings.HasPrefix(line, "filter") {
			currentFilter = FilterInfo{}
			inFilterBlock = true

			parts := strings.Fields(line)
			for i, part := range parts {
				if (part == "pref" || part == "prio") && i+1 < len(parts) {
					currentFilter.Priority = parts[i+1]
				}
				if part == "flower" {
					currentFilter.Type = "flower"
				}
				if part == "u32" {
					currentFilter.Type = "u32"
				}
				if part == "handle" && i+1 < len(parts) {
					currentFilter.Handle = parts[i+1]
				}
				if part == "fh" && i+1 < len(parts) {
					currentFilter.Handle = parts[i+1]
				}
			}

			if strings.Contains(line, targetIP) && currentFilter.Handle != "" {
				filters = append(filters, currentFilter)
				inFilterBlock = false
				continue
			}
		}

		if inFilterBlock && currentFilter.Handle != "" {
			if strings.Contains(line, "match "+targetIP) ||
				strings.Contains(line, "src "+targetIP) ||
				strings.Contains(line, "src_ip "+targetIP) ||
				strings.Contains(line, "dst "+targetIP) ||
				strings.Contains(line, "dst_ip "+targetIP) {
				filters = append(filters, currentFilter)
				inFilterBlock = false
			}
		}
	}

	return filters
}

// AddDefaultFilterOnDevice adds default filters to steer traffic to the unrestricted class (1:99)
func AddDefaultFilterOnDevice(dev, allowedIP string) error {
	ipOnly := strings.Split(allowedIP, "/")[0]
	protocol := "ip"
	matchType := "ip"
	if strings.Contains(ipOnly, ":") {
		protocol = "ipv6"
		matchType = "ip6"
	}

	// Add default upload filter
	uploadCmd := exec.Command(config.TCPath, "filter", "add", "dev", dev,
		"parent", "1:",
		"protocol", protocol,
		"prio", "9999",
		"u32", "match", matchType, "src", ipOnly,
		"flowid", "1:99")
	if output, err := uploadCmd.CombinedOutput(); err != nil {
		return fmt.Errorf("failed to add default upload filter on %s: %v, output: %s", dev, err, output)
	}

	// Add default download filter
	downloadCmd := exec.Command(config.TCPath, "filter", "add", "dev", dev,
		"parent", "1:",
		"protocol", protocol,
		"prio", "9999",
		"u32", "match", matchType, "dst", ipOnly,
		"flowid", "1:99")
	if output, err := downloadCmd.CombinedOutput(); err != nil {
		return fmt.Errorf("failed to add default download filter on %s: %v, output: %s", dev, err, output)
	}
	return nil
}
