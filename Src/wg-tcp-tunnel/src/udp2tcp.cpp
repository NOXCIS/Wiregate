// wg-tcp-tunnel - udp2tcp.cpp
// SPDX-FileCopyrightText: 2023-2025 Arkadiusz Bokowy and contributors
// SPDX-License-Identifier: MIT

#include "udp2tcp.h"

#include <array>
#include <chrono>
#include <functional>
#include <memory>
#include <regex>
#include <stdexcept>
#include <string>

#include <boost/asio.hpp>
#include <boost/log/trivial.hpp>

// OpenSSL headers for certificate hostname verification
#if ENABLE_TLS
#include <openssl/x509.h>
#include <openssl/x509v3.h>
#include <openssl/ssl.h>
#endif

#include "utils.hpp"

namespace wg::tunnel {

namespace asio = boost::asio;
#if ENABLE_TLS
namespace ssl = asio::ssl;
#endif
#if ENABLE_WEBSOCKET
namespace beast = boost::beast;
namespace ws = beast::websocket;
#endif
using namespace std::placeholders;
#define LOG(lvl) BOOST_LOG_TRIVIAL(lvl) << "udp2tcp::"

auto udp2tcp::run(utils::transport transport) -> void {
	m_ep_tcp_dest_cache = asio::ip::tcp::endpoint();
	LOG(info) << "run: " << utils::to_string(m_ep_udp_acc) << " >> "
	          << utils::to_string(m_ep_tcp_dest_cache);
	m_transport = transport;
	
	// Configure UDP socket receive buffer to handle high packet rates
	// Default is often ~200KB, increase to 1MB to reduce packet drops
	try {
		asio::socket_base::receive_buffer_size option(1024 * 1024); // 1MB
		m_socket_udp_acc.set_option(option);
		LOG(debug) << "UDP receive buffer set to 1MB";
	} catch (const std::exception & e) {
		LOG(warning) << "Failed to set UDP receive buffer size: " << e.what();
	}

#if ENABLE_TLS
	if (m_transport == utils::transport::tls || m_transport == utils::transport::wss) {
		if (!init_ssl_context()) {
			LOG(error) << "run: Failed to initialize SSL context";
			return;
		}
		LOG(info) << "run: TLS enabled";
	}
#endif
	
#if ENABLE_WEBSOCKET
	// Ensure that the WebSocket stream will be binary
	m_ws.binary(true);
#endif

	// Start connection cleanup timer
	do_cleanup_init();
	
	// Start UDP receive loop
	do_send();
	
	// If warmup is enabled, send dummy packets to pre-establish connections
	if (m_warmup_enabled) {
		do_warmup_init();
	}
}

// Helper function to verify hostname against certificate CN and SAN
#if ENABLE_TLS
namespace {
	bool verify_hostname(const std::string& hostname, X509* cert) {
		if (!cert || hostname.empty()) return false;
		
		// First, try to match against Subject Alternative Name (SAN)
		STACK_OF(GENERAL_NAME)* san_names = static_cast<STACK_OF(GENERAL_NAME)*>(
			X509_get_ext_d2i(cert, NID_subject_alt_name, nullptr, nullptr));
		
		if (san_names) {
			int san_count = sk_GENERAL_NAME_num(san_names);
			for (int i = 0; i < san_count; i++) {
				GENERAL_NAME* san_name = sk_GENERAL_NAME_value(san_names, i);
				if (san_name->type == GEN_DNS) {
					ASN1_IA5STRING* dns_name = san_name->d.dNSName;
					std::string cert_dns(
						reinterpret_cast<const char*>(ASN1_STRING_get0_data(dns_name)),
						static_cast<size_t>(ASN1_STRING_length(dns_name)));
					
					// Exact match
					if (cert_dns == hostname) {
						sk_GENERAL_NAME_pop_free(san_names, GENERAL_NAME_free);
						return true;
					}
					
					// Wildcard match (e.g., *.example.com)
					if (cert_dns.size() > 2 && cert_dns[0] == '*' && cert_dns[1] == '.') {
						std::string wildcard_domain = cert_dns.substr(2);
						size_t dot_pos = hostname.find('.');
						if (dot_pos != std::string::npos) {
							std::string hostname_domain = hostname.substr(dot_pos + 1);
							if (hostname_domain == wildcard_domain) {
								sk_GENERAL_NAME_pop_free(san_names, GENERAL_NAME_free);
								return true;
							}
						}
					}
				}
			}
			sk_GENERAL_NAME_pop_free(san_names, GENERAL_NAME_free);
		}
		
		// Fallback to Common Name (CN) in subject
		X509_NAME* subject = X509_get_subject_name(cert);
		if (subject) {
			int cn_index = X509_NAME_get_index_by_NID(subject, NID_commonName, -1);
			if (cn_index >= 0) {
				X509_NAME_ENTRY* cn_entry = X509_NAME_get_entry(subject, cn_index);
				if (cn_entry) {
					ASN1_STRING* cn_asn1 = X509_NAME_ENTRY_get_data(cn_entry);
					if (cn_asn1) {
						std::string cn(
							reinterpret_cast<const char*>(ASN1_STRING_get0_data(cn_asn1)),
							static_cast<size_t>(ASN1_STRING_length(cn_asn1)));
						if (cn == hostname) {
							return true;
						}
					}
				}
			}
		}
		
		return false;
	}
	
	// Helper to check if a string looks like an IP address
	bool is_ip_address(const std::string& str) {
		if (str.empty()) return false;
		for (char c : str) {
			if (!std::isdigit(static_cast<unsigned char>(c)) && c != '.' && c != ':' && c != '[' && c != ']') {
				return false;
			}
		}
		return true;
	}
} // anonymous namespace
#endif

#if ENABLE_TLS
auto udp2tcp::init_ssl_context() -> bool {
	try {
		m_ssl_ctx = std::make_unique<ssl::context>(ssl::context::tlsv12_client);
		
		// Set TLS options
		m_ssl_ctx->set_options(
			ssl::context::default_workarounds |
			ssl::context::no_sslv2 |
			ssl::context::no_sslv3 |
			ssl::context::no_tlsv1 |
			ssl::context::no_tlsv1_1);
		
		// Configure certificate verification
		if (m_tls_config.skip_verification) {
			LOG(warning) << "init_ssl_context: Certificate verification disabled (insecure)";
			m_ssl_ctx->set_verify_mode(ssl::verify_none);
		} else if (m_tls_config.allow_self_signed) {
			LOG(info) << "init_ssl_context: Allowing self-signed certificates with hostname verification";
			m_ssl_ctx->set_verify_mode(ssl::verify_peer);
			
			// Capture hostname for verification - self-signed certs must match expected hostname
			std::string expected_hostname = m_tcp_dest_hostname;
			m_ssl_ctx->set_verify_callback([expected_hostname](bool preverified, ssl::verify_context& ctx) {
				// Skip hostname verification for IP addresses (can't verify hostname against IP)
				if (expected_hostname.empty() || is_ip_address(expected_hostname)) {
					// Allow self-signed without hostname verification for IPs
				return true;
				}
				
				// Get the certificate from the verify context
				X509_STORE_CTX* cts = ctx.native_handle();
				X509* cert = X509_STORE_CTX_get_current_cert(cts);
				
				if (!cert) {
					LOG(warning) << "init_ssl_context: Hostname verification failed - no certificate";
					return false;
				}
				
				// Verify hostname matches certificate CN or SAN
				if (!verify_hostname(expected_hostname, cert)) {
					LOG(warning) << "init_ssl_context: Hostname verification failed - certificate does not match: " << expected_hostname;
					return false;
				}
				
				LOG(debug) << "init_ssl_context: Hostname verification passed for: " << expected_hostname;
				return true; // Allow self-signed certificate if hostname matches
			});
		} else if (m_tls_config.verify) {
			m_ssl_ctx->set_verify_mode(ssl::verify_peer);
			// Load default CA certificates
			m_ssl_ctx->set_default_verify_paths();
			if (!m_tls_config.ca_path.empty()) {
				m_ssl_ctx->load_verify_file(m_tls_config.ca_path);
				LOG(debug) << "init_ssl_context: Loaded CA certificate from " << m_tls_config.ca_path;
			}
		}
		
		return true;
	} catch (const std::exception & e) {
		LOG(error) << "init_ssl_context: " << e.what();
		return false;
	}
}
#endif

auto udp2tcp::to_string(bool verbose) -> std::string {
	std::string str = utils::to_string(m_ep_udp_sender);
	if (verbose)
		str += " -> " + utils::to_string(m_ep_udp_acc);
	str += " >> ";
	if (verbose)
		str += utils::to_string(m_socket_tcp_dest.local_endpoint()) + " -> ";
	str += utils::to_string(m_socket_tcp_dest.remote_endpoint());
	return str;
}

auto udp2tcp::do_connect() -> void {
	try {
		m_ep_tcp_dest_cache = m_ep_tcp_dest_provider.tcp_dest_ep();
		// Ensure the socket is in a clean state before connecting
		if (m_socket_tcp_dest.is_open()) {
			m_socket_tcp_dest.close();
		}
		// Open the socket with the correct protocol family
		m_socket_tcp_dest.open(m_ep_tcp_dest_cache.protocol());
		LOG(debug) << "connect: Connecting to " << utils::to_string(m_ep_tcp_dest_cache);
		m_socket_tcp_dest.async_connect(m_ep_tcp_dest_cache,
		                                [this](const auto & ec) { do_connect_handler(ec); });
	} catch (const std::exception & e) {
		LOG(error) << "connect: Get destination TCP endpoint: " << e.what();
		// Handle next UDP packet
		do_send();
	}
}

auto udp2tcp::do_connect_handler(const boost::system::error_code & ec) -> void {

	if (ec) {
		LOG(error) << "connect [" << utils::to_string(m_ep_tcp_dest_cache)
		           << "]: " << ec.message();
		m_socket_tcp_dest.close();
		// Handle next UDP packet
		do_send();
		return;
	}

	LOG(debug) << "connect: Connected: peer=" << utils::to_string(m_ep_tcp_dest_cache);

	// Optimize TCP socket for UDP-over-TCP tunneling (TCP_NODELAY + large buffers)
	// This is critical for bandwidth performance - without TCP_NODELAY, Nagle's algorithm
	// causes significant bandwidth loss by batching small UDP packets
	utils::socket_optimize_for_tunnel(m_socket_tcp_dest);

	if (m_tcp_keep_alive_idle_time > 0) {
		LOG(debug) << "tcp-keepalive [" << utils::to_string(m_socket_tcp_dest.remote_endpoint())
		           << "]: idle=" << m_tcp_keep_alive_idle_time;
		utils::socket_set_keep_alive_idle(m_socket_tcp_dest, m_tcp_keep_alive_idle_time);
		m_socket_tcp_dest.set_option(asio::socket_base::keep_alive(true));
		m_socket_tcp_dest.set_option(asio::socket_base::linger(true, 0));
	}

#if ENABLE_TLS
	if (m_transport == utils::transport::tls) {
		// Create SSL stream and perform TLS handshake
		m_ssl_stream = std::make_unique<ssl::stream<asio::ip::tcp::socket &>>(m_socket_tcp_dest, *m_ssl_ctx);
		
		// Set SNI (Server Name Indication) for hostname-based server selection
		if (!m_tcp_dest_hostname.empty() && !is_ip_address(m_tcp_dest_hostname)) {
			SSL_set_tlsext_host_name(m_ssl_stream->native_handle(), m_tcp_dest_hostname.c_str());
			LOG(debug) << "connect: Set SNI hostname: " << m_tcp_dest_hostname;
		}
		
		LOG(debug) << "connect: TLS handshake: peer=" << utils::to_string(m_ep_tcp_dest_cache);
		m_ssl_stream->async_handshake(ssl::stream_base::client,
		                              [this](const auto & ec) { do_tls_handshake_handler(ec); });
		return;
	}
#if ENABLE_WEBSOCKET
	if (m_transport == utils::transport::wss) {
		// Create SSL stream and perform TLS handshake first
		m_ssl_stream = std::make_unique<ssl::stream<asio::ip::tcp::socket &>>(m_socket_tcp_dest, *m_ssl_ctx);
		
		// Set SNI (Server Name Indication) for hostname-based server selection
		if (!m_tcp_dest_hostname.empty() && !is_ip_address(m_tcp_dest_hostname)) {
			SSL_set_tlsext_host_name(m_ssl_stream->native_handle(), m_tcp_dest_hostname.c_str());
			LOG(debug) << "connect: Set SNI hostname for WSS: " << m_tcp_dest_hostname;
		}
		
		LOG(debug) << "connect: TLS handshake for WSS: peer=" << utils::to_string(m_ep_tcp_dest_cache);
		m_ssl_stream->async_handshake(ssl::stream_base::client,
		                              [this](const auto & ec) { do_tls_handshake_handler(ec); });
		return;
	}
#endif
#endif

#if ENABLE_WEBSOCKET
	if (m_transport == utils::transport::websocket) {
		// Set suggested timeout settings for the websocket client
		m_ws.set_option(ws::stream_base::timeout::suggested(beast::role_type::client));
		// Modify the client handshake request headers
		m_ws.set_option(ws::stream_base::decorator([&](ws::request_type & req) {
			for (const auto & [key, value] : m_ws_headers)
				req.set(key, value);
		}));
		LOG(debug) << "connect: Handshake: peer=" << utils::to_string(m_ep_tcp_dest_cache);
		// Perform WebSocket handshake asynchronously. In order to override the hard-coded "Host"
		// header, user needs to provide the "Host" header via ws_headers() method.
		m_ws.async_handshake("example.com", "/",
		                     [this](const auto & ec) { do_ws_handshake_handler(ec); });
		return;
	}
#endif

	// Start handling application-level keep-alive
	do_app_keep_alive_init();
	// Start handling TCP packets
	do_recv_init();

	// Send UDP packet which was waiting for TCP connection
	// Next UDP packet will be received after this send completes
	m_tcp_send_in_progress = true;
	do_send_buffer();
}

#if ENABLE_TLS
auto udp2tcp::do_tls_handshake_handler(const boost::system::error_code & ec) -> void {
	if (ec) {
		LOG(error) << "tls-handshake [" << utils::to_string(m_ep_tcp_dest_cache)
		           << "]: " << ec.message();
		m_ssl_stream.reset();
		m_socket_tcp_dest.close();
		// Handle next UDP packet - will trigger reconnect
		do_send();
		return;
	}

	LOG(debug) << "tls-handshake: Completed: peer=" << utils::to_string(m_ep_tcp_dest_cache);

#if ENABLE_WEBSOCKET
	if (m_transport == utils::transport::wss) {
		// Now perform WebSocket handshake over TLS
		m_wss = std::make_unique<ws::stream<ssl::stream<asio::ip::tcp::socket &> &>>(*m_ssl_stream);
		m_wss->binary(true);
		m_wss->set_option(ws::stream_base::timeout::suggested(beast::role_type::client));
		m_wss->set_option(ws::stream_base::decorator([&](ws::request_type & req) {
			for (const auto & [key, value] : m_ws_headers)
				req.set(key, value);
		}));
		LOG(debug) << "tls-handshake: WSS handshake: peer=" << utils::to_string(m_ep_tcp_dest_cache);
		m_wss->async_handshake("example.com", "/",
		                       [this](const auto & ec) { do_ws_handshake_handler(ec); });
		return;
	}
#endif

	// TLS-only mode - start handling packets
	do_app_keep_alive_init();
	do_recv_init();
	m_tcp_send_in_progress = true;
	do_send_buffer();
}
#endif

#if ENABLE_WEBSOCKET
auto udp2tcp::do_ws_handshake_handler(const boost::system::error_code & ec) -> void {
	if (ec) {
		LOG(error) << "ws-handshake [" << utils::to_string(m_ep_tcp_dest_cache)
		           << "]: " << ec.message();
#if ENABLE_TLS
		if (m_transport == utils::transport::wss) {
			m_wss.reset();
			m_ssl_stream.reset();
		}
#endif
		m_socket_tcp_dest.close();
		// Handle next UDP packet - will trigger reconnect
	do_send();
		return;
	}

	LOG(debug) << "ws-handshake: Completed: peer=" << utils::to_string(m_ep_tcp_dest_cache);

	// Start handling application-level keep-alive
	do_app_keep_alive_init();
	// Start handling TCP packets
	do_recv_init();

	// Send UDP packet which was waiting for TCP connection
	// Next UDP packet will be received after this send completes
	m_tcp_send_in_progress = true;
	do_send_buffer();
}
#endif

auto udp2tcp::do_app_keep_alive_init() -> void {
	do_app_keep_alive(true);
}

auto udp2tcp::do_app_keep_alive(bool init) -> void {

	// This call is a no-op if keep-alive is disabled
	if (m_app_keep_alive_idle_time == 0)
		return;

	auto time = std::chrono::seconds(m_app_keep_alive_idle_time);
	// Set or update timer and check whether the previous handler was cancelled
	if (m_app_keep_alive_timer.expires_after(time) == 0 && !init)
		return;

	LOG(trace) << "app-keepalive [" << to_string() << "]: idle=" << m_app_keep_alive_idle_time;
	m_app_keep_alive_timer.async_wait([this](const auto & ec) { do_app_keep_alive_handler(ec); });
}

auto udp2tcp::do_app_keep_alive_handler(const boost::system::error_code & ec) -> void {

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "app-keepalive [" << to_string() << "]: " << ec.message();
		return;
	}

	if (!m_socket_tcp_dest.is_open())
		return;

	// Don't send keepalive if a data send is in progress (shared buffer)
	if (m_tcp_send_in_progress) {
		// Reschedule keepalive
		do_app_keep_alive_init();
		return;
	}

	LOG(debug) << "app-keepalive [" << to_string() << "]: Sending keep-alive packet";

	// Send a control packet asynchronously
	m_tcp_send_in_progress = true;
	m_tcp_send_header = utils::ip::udp::header(m_ep_udp_sender.port(), m_ep_udp_acc.port(), 0);
	asio::async_write(m_socket_tcp_dest, asio::buffer(&m_tcp_send_header, sizeof(m_tcp_send_header)),
	                  [this](const auto & ec, size_t length) { do_keepalive_send_handler(ec, length); });
}

auto udp2tcp::do_keepalive_send_handler(const boost::system::error_code & ec, size_t length) -> void {
	m_tcp_send_in_progress = false;

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "keepalive-send [" << to_string() << "]: " << ec.message();
		// Connection failed - close socket so next UDP packet triggers reconnect
		m_app_keep_alive_timer.cancel();
		m_socket_tcp_dest.close();
		// Resume UDP receiving
		do_send();
		return;
	}

	LOG(trace) << "keepalive-send [" << to_string() << "]: len=" << length;

	// Initialize next keep-alive timer
	do_app_keep_alive_init();

	// Resume UDP receiving (in case it was waiting)
	do_send();
}

auto udp2tcp::do_send() -> void {
	// Allow overlapping receives - async operations are thread-safe
	// This allows multiple UDP packets to be queued for TCP send
	m_socket_udp_acc.async_receive_from(
	    asio::buffer(m_buffer_send), m_ep_udp_sender,
	    [this](const auto & ec, size_t length) { do_send_handler(ec, length); });
}

auto udp2tcp::do_send_buffer() -> void {
	LOG(trace) << "send [" << to_string(true) << "]: len=" << m_buffer_send_length;
	switch (m_transport) {
	case utils::transport::raw: {
		// Send payload with attached UDP header asynchronously
		m_tcp_send_header = utils::ip::udp::header(m_ep_udp_sender.port(), m_ep_udp_acc.port(),
		                              static_cast<uint16_t>(m_buffer_send_length));
		const std::array<asio::const_buffer, 2> iovec{ asio::buffer(&m_tcp_send_header, sizeof(m_tcp_send_header)),
			                                           asio::buffer(m_buffer_send,
			                                                        m_buffer_send_length) };
		asio::async_write(m_socket_tcp_dest, iovec,
		                  [this](const auto & ec, size_t length) { do_send_buffer_handler(ec, length); });
	} break;
#if ENABLE_WEBSOCKET
	case utils::transport::websocket:
		m_ws.async_write(asio::buffer(m_buffer_send, m_buffer_send_length),
		                 [this](const auto & ec, size_t length) { do_send_buffer_handler(ec, length); });
		break;
#endif
	}
}

auto udp2tcp::do_send_buffer_handler(const boost::system::error_code & ec, size_t length) -> void {
	m_tcp_send_in_progress = false;

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "send-buffer [" << to_string() << "]: " << ec.message();
		// Connection failed - close socket so next UDP packet triggers reconnect
		m_app_keep_alive_timer.cancel();
		m_socket_tcp_dest.close();
		// Clear queue since connection is lost - packets would fail anyway
		while (!m_udp_queue.empty()) {
			m_udp_queue.pop();
		}
	} else {
		LOG(trace) << "send-buffer [" << to_string() << "]: sent " << length << " bytes";
		do_app_keep_alive();
		
		// Process queued packets if any
		if (!m_udp_queue.empty()) {
			do_process_queue();
			return;  // do_process_queue will continue the chain
		}
	}

	// Handle next UDP packet (only if no queued packets to process)
	do_send();
}

auto udp2tcp::do_process_queue() -> void {
	if (m_udp_queue.empty()) {
		do_send();
		return;
	}

	if (!m_socket_tcp_dest.is_open()) {
		LOG(debug) << "process-queue: Connection closed, clearing queue (size: " << m_udp_queue.size() << ")";
		while (!m_udp_queue.empty()) {
			m_udp_queue.pop();
		}
		do_send();
		return;
	}

	// Get next packet from queue
	queued_packet pkt = std::move(m_udp_queue.front());
	m_udp_queue.pop();

	LOG(trace) << "process-queue: Processing queued packet (remaining: " << m_udp_queue.size() << ")";

	// CRITICAL: Restore sender endpoint for WireGuard compatibility
	m_ep_udp_sender = pkt.sender;
	
	// Copy data to send buffer
	std::copy(pkt.data.begin(), pkt.data.end(), m_buffer_send.begin());
	m_buffer_send_length = pkt.length;

	// Start async send
	m_tcp_send_in_progress = true;
	do_send_buffer();
}

auto udp2tcp::do_send_handler(const boost::system::error_code & ec, size_t length) -> void {

	if (ec) {
		LOG(error) << "send [" << utils::to_string(m_ep_udp_sender) << "]: " << ec.message();
		// Try to recover from error
		do_send();
		return;
	}

	// Get or create connection for this UDP source (WireGuard peer)
	auto conn = get_or_create_connection(m_ep_udp_sender);
	if (!conn) {
		LOG(warning) << "send: Max connections reached, dropping packet";
		do_send();
		return;
	}

	// Dispatch all connection state access through the strand to ensure thread safety
	// This handler can run on any thread, but connection state must be accessed serially
	asio::dispatch(conn->strand, [this, conn, length]() {
		// TIMING: Record packet arrival time
		auto packet_arrival = std::chrono::high_resolution_clock::now();
		conn->packet_arrival_time = packet_arrival;
		conn->packet_sequence++;
		
		// Calculate inter-packet timing
		if (conn->last_packet_time.time_since_epoch().count() > 0) {
			auto inter_packet_delay = std::chrono::duration_cast<std::chrono::microseconds>(
				packet_arrival - conn->last_packet_time).count();
			LOG(debug) << "PACKET_TIMING [" << utils::to_string(m_ep_udp_sender) 
			           << "]: packet_seq=" << conn->packet_sequence 
			           << " size=" << length 
			           << " inter_packet_delay=" << inter_packet_delay << "us";
		}
		conn->last_packet_time = packet_arrival;

		// Update last activity time
		conn->last_activity = std::chrono::steady_clock::now();

		// If this connection's send is in progress, queue the packet
		if (conn->send_in_progress) {
		// TIMING: Record queue time
		auto queue_time = std::chrono::high_resolution_clock::now();
		conn->queue_time = queue_time;
		auto time_to_queue = std::chrono::duration_cast<std::chrono::microseconds>(
			queue_time - packet_arrival).count();
		// Check queue size limit to prevent unbounded growth
		if (conn->send_queue.size() >= m_max_queue_size) {
			LOG(warning) << "send: Queue full for " << utils::to_string(m_ep_udp_sender) 
			             << ", dropping oldest packet (queue size: " << conn->send_queue.size() << ")";
			conn->send_queue.pop();
		}
		
		// Queue the packet with sender endpoint preserved for WireGuard compatibility
		queued_packet pkt;
		pkt.sender = m_ep_udp_sender;  // CRITICAL: Preserve sender for response routing
		pkt.data.assign(m_buffer_send.begin(), m_buffer_send.begin() + length);
		pkt.length = length;
		conn->send_queue.push(std::move(pkt));
		
		LOG(debug) << "PACKET_TIMING [" << utils::to_string(m_ep_udp_sender) 
		           << "]: packet_seq=" << conn->packet_sequence 
		           << " QUEUED after " << time_to_queue << "us"
		           << " queue_size=" << conn->send_queue.size();
		
		// Continue receiving UDP packets while TCP send completes
		do_send();
		return;
	}

	// Copy data to connection's send buffer
	std::copy(m_buffer_send.begin(), m_buffer_send.begin() + length, conn->buffer_send.begin());
	conn->buffer_send_length = length;

		// Check and start connection if needed
		if (!conn->is_connected && !conn->connecting) {
			conn->connecting = true;
			do_source_connect(conn);
			// Continue receiving UDP packets while connecting
			do_send();
			return;
		}
		
		// If connection is in progress, queue the packet
		if (conn->connecting) {
		// TIMING: Record queue time
		auto queue_time = std::chrono::high_resolution_clock::now();
		conn->queue_time = queue_time;
		auto time_to_queue = std::chrono::duration_cast<std::chrono::microseconds>(
			queue_time - packet_arrival).count();
		// Check queue size limit to prevent unbounded growth
		if (conn->send_queue.size() >= m_max_queue_size) {
			LOG(warning) << "send: Queue full for " << utils::to_string(m_ep_udp_sender) 
			             << ", dropping oldest packet (queue size: " << conn->send_queue.size() << ")";
			conn->send_queue.pop();
		}
		
		// Queue the packet with sender endpoint preserved for WireGuard compatibility
		queued_packet pkt;
		pkt.sender = m_ep_udp_sender;  // CRITICAL: Preserve sender for response routing
		pkt.data.assign(m_buffer_send.begin(), m_buffer_send.begin() + length);
		pkt.length = length;
		conn->send_queue.push(std::move(pkt));
		
		LOG(debug) << "PACKET_TIMING [" << utils::to_string(m_ep_udp_sender) 
		           << "]: packet_seq=" << conn->packet_sequence 
		           << " QUEUED (connecting) after " << time_to_queue << "us"
		           << " queue_size=" << conn->send_queue.size();
		
		// Continue receiving UDP packets while connecting
		do_send();
		return;
	}

	// TIMING: Record time to TCP write start
	auto time_to_write = std::chrono::duration_cast<std::chrono::microseconds>(
		std::chrono::high_resolution_clock::now() - packet_arrival).count();
	LOG(debug) << "PACKET_TIMING [" << utils::to_string(m_ep_udp_sender) 
	           << "]: packet_seq=" << conn->packet_sequence 
	           << " tcp_write_start after " << time_to_write << "us";

		// Start async send
		conn->send_in_progress = true;
		conn->tcp_write_start = std::chrono::high_resolution_clock::now();
		do_source_send_buffer(conn);
		
		// Continue receiving UDP packets (allows concurrent sends to different peers)
		do_send();
	});
}

auto udp2tcp::do_recv_init() -> void {
	switch (m_transport) {
	case utils::transport::raw:
		do_recv(sizeof(utils::ip::udp::header), true);
		break;
#if ENABLE_WEBSOCKET
	case utils::transport::websocket:
		do_ws_recv();
		break;
#endif
	}
}

auto udp2tcp::do_recv(std::size_t rlen, bool ctrl) -> void {
	m_buffer_recv.consume(m_buffer_recv.size()); // Clear any previous data
	asio::async_read(
	    m_socket_tcp_dest, m_buffer_recv, asio::transfer_exactly(rlen),
	    [this, ctrl](const auto & ec, size_t length) { do_recv_handler(ec, length, ctrl); });
}

auto udp2tcp::do_recv_handler(const boost::system::error_code & ec, size_t length, bool ctrl)
    -> void {

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		if (ec == asio::error::eof || ec == asio::error::connection_reset) {
			LOG(debug) << "recv: Connection closed: peer="
			           << utils::to_string(m_ep_tcp_dest_cache);
			m_ep_tcp_dest_cache = asio::ip::tcp::endpoint();
			m_app_keep_alive_timer.cancel();
			m_tcp_send_in_progress = false;
			m_socket_tcp_dest.close();
			// Ensure UDP receiver continues - next packet will trigger reconnect
			do_send();
			return;
		}
		LOG(error) << "recv [" << to_string() << "]: " << ec.message();
		// Try to recover from error
		do_recv_init();
		return;
	}

	LOG(trace) << "recv [" << to_string(true) << "]: len=" << length;

	if (ctrl) {
		auto header =
		    reinterpret_cast<const utils::ip::udp::header *>(m_buffer_recv.data().data());
		if (!header->valid()) {
			LOG(warning) << "recv [" << to_string() << "]: Invalid UDP header";
			// Handle next TCP packet
			do_recv_init();
			return;
		}
		// Check if the packet is a control packet
		if (header->m_length == 0) {
			// Handle next TCP packet
			do_recv_init();
			return;
		}
		// Handle UDP packet payload
		do_recv(header->m_length);
		return;
	}

	if (m_ep_udp_sender.port() != 0) {
		// Copy data to persistent buffer for async send
		auto data = m_buffer_recv.data();
		m_buffer_udp_send_length = asio::buffer_size(data);
		asio::buffer_copy(asio::buffer(m_buffer_udp_send), data);
		m_socket_udp_acc.async_send_to(
		    asio::buffer(m_buffer_udp_send, m_buffer_udp_send_length), m_ep_udp_sender,
		    [this](const auto & ec, size_t length) { do_udp_send_handler(ec, length); });
		return;
	}

	// Handle next TCP packet
	do_recv_init();
}

auto udp2tcp::do_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "udp-send [" << utils::to_string(m_ep_udp_sender) << "]: " << ec.message();
	} else {
		LOG(trace) << "udp-send [" << utils::to_string(m_ep_udp_sender) << "]: len=" << length;
		do_app_keep_alive();
	}

	// Handle next TCP packet
	do_recv_init();
}

#if ENABLE_WEBSOCKET

auto udp2tcp::do_ws_recv() -> void {
	m_ws_buffer_recv.clear();
	m_ws.async_read(m_ws_buffer_recv,
	                [this](const auto & ec, size_t length) { do_ws_recv_handler(ec, length); });
}

auto udp2tcp::do_ws_recv_handler(const boost::system::error_code & ec, size_t length) -> void {

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		if (ec == asio::error::eof || ec == asio::error::connection_reset) {
			LOG(debug) << "recv: Connection closed: peer="
			           << utils::to_string(m_ep_tcp_dest_cache);
			m_ep_tcp_dest_cache = asio::ip::tcp::endpoint();
			m_app_keep_alive_timer.cancel();
			m_tcp_send_in_progress = false;
			m_socket_tcp_dest.close();
			// Ensure UDP receiver continues - next packet will trigger reconnect
			do_send();
			return;
		}
		LOG(error) << "recv [" << to_string() << "]: " << ec.message();
		// Try to recover from error
		do_ws_recv();
		return;
	}

	LOG(trace) << "recv [" << to_string(true) << "]: len=" << length;

	if (m_ep_udp_sender.port() != 0) {
		// Copy data to persistent buffer for async send
		auto data = m_ws_buffer_recv.data();
		m_buffer_udp_send_length = asio::buffer_size(data);
		asio::buffer_copy(asio::buffer(m_buffer_udp_send), data);
		m_socket_udp_acc.async_send_to(
		    asio::buffer(m_buffer_udp_send, m_buffer_udp_send_length), m_ep_udp_sender,
		    [this](const auto & ec, size_t length) { do_ws_udp_send_handler(ec, length); });
		return;
	}

	// Handle next TCP packet
	do_ws_recv();
}

auto udp2tcp::do_ws_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "udp-send [" << utils::to_string(m_ep_udp_sender) << "]: " << ec.message();
	} else {
		LOG(trace) << "udp-send [" << utils::to_string(m_ep_udp_sender) << "]: len=" << length;
	}

	// Handle next TCP packet
	do_ws_recv();
}

#endif

// ============================================================================
// Per-Source Connection Management (for WireGuard peer isolation)
// ============================================================================

auto udp2tcp::get_or_create_connection(const asio::ip::udp::endpoint & source) 
    -> std::shared_ptr<source_connection> {
	std::string key = utils::to_string(source);
	
	// Lock to prevent race conditions in multi-threaded mode
	std::lock_guard<std::mutex> lock(m_connections_mutex);
	
	auto it = m_source_connections.find(key);
	if (it != m_source_connections.end()) {
		return it->second;
	}
	
	// Check connection limit
	if (m_source_connections.size() >= m_max_connections) {
		LOG(warning) << "get_or_create_connection: Max connections reached (" << m_max_connections << ")";
		return nullptr;
	}
	
	// Create new connection for this source
	auto conn = std::make_shared<source_connection>(m_ioc);
	conn->udp_source = source;
	conn->last_activity = std::chrono::steady_clock::now();
	
	m_source_connections[key] = conn;
	LOG(debug) << "get_or_create_connection: Created new connection for " << key 
	           << " (total: " << m_source_connections.size() << ")";
	
	return conn;
}

// Helper function to safely close a source connection
auto udp2tcp::close_source_connection(std::shared_ptr<source_connection> conn) -> void {
	if (!conn) return;
	
	// Set flags first to prevent new operations from starting
	// Note: close_source_connection should be called from within strand context
	// but we set flags here defensively
	conn->is_connected = false;
	conn->connecting = false;
	conn->send_in_progress = false;
	
	// Cancel any pending async operations
	if (conn->socket.is_open()) {
		boost::system::error_code cancel_ec;
		conn->socket.cancel(cancel_ec);
		// Ignore cancel errors - socket might already be closed
	}
	
	// Close socket
	boost::system::error_code close_ec;
	conn->socket.close(close_ec);
	// Ignore close errors - socket might already be closed
	
	// Clear send queue and buffers
	while (!conn->send_queue.empty()) {
		conn->send_queue.pop();
	}
	conn->buffer_send_length = 0;
	conn->invalid_header_count = 0;
	
#if ENABLE_WEBSOCKET
	conn->ws_stream.reset();
#endif
}

auto udp2tcp::do_source_connect(std::shared_ptr<source_connection> conn) -> void {
	// Note: do_source_connect should be called from within strand context
	// Verify that we're the one who should be connecting (defensive check)
	if (!conn->connecting) {
		LOG(warning) << "source-connect: Connection flag not set for " 
		             << utils::to_string(conn->udp_source) << ", aborting";
		return;
	}
	
	// Check if already connected (race condition: connection completed between check and now)
	if (conn->is_connected && conn->socket.is_open()) {
		LOG(debug) << "source-connect: Already connected for " 
		           << utils::to_string(conn->udp_source);
		conn->connecting = false;
		return;
	}
	
	try {
		conn->tcp_endpoint = m_ep_tcp_dest_provider.tcp_dest_ep();
		
		// Ensure the socket is in a clean state before connecting
		// Cancel any pending async operations first
		if (conn->socket.is_open()) {
			boost::system::error_code cancel_ec;
			conn->socket.cancel(cancel_ec);
			// Close the socket to ensure clean state
			boost::system::error_code close_ec;
			conn->socket.close(close_ec);
		}
		
		// Open the socket with the correct protocol family
		conn->socket.open(conn->tcp_endpoint.protocol());
		
		// Ensure connection state flags are correct (connecting should already be true)
		conn->is_connected = false;
		
		LOG(debug) << "source-connect: Connecting to " << utils::to_string(conn->tcp_endpoint)
		           << " for " << utils::to_string(conn->udp_source);
		
		conn->socket.async_connect(conn->tcp_endpoint,
		    asio::bind_executor(conn->strand, 
		        [this, conn](const auto & ec) { do_source_connect_handler(conn, ec); }));
	} catch (const std::exception & e) {
		LOG(error) << "source-connect: Exception during connection setup for " 
		           << utils::to_string(conn->udp_source) << ": " << e.what();
		conn->is_connected = false;
		conn->connecting = false;
		close_source_connection(conn);
	}
}

auto udp2tcp::do_source_connect_handler(std::shared_ptr<source_connection> conn, 
                                        const boost::system::error_code & ec) -> void {
	// Clear connecting flag regardless of success/failure
		conn->connecting = false;
	
	if (ec) {
		// Check if error is due to operation being canceled (socket closed by another thread)
		if (ec == asio::error::operation_aborted || ec == asio::error::bad_descriptor) {
			LOG(debug) << "source-connect [" << utils::to_string(conn->tcp_endpoint)
			           << "]: Connection canceled or socket closed";
		} else {
			LOG(error) << "source-connect [" << utils::to_string(conn->tcp_endpoint)
			           << "]: " << ec.message();
		}
		close_source_connection(conn);
		return;
	}

	// Double-check socket is still open (might have been closed by another thread)
	if (!conn->socket.is_open()) {
		LOG(debug) << "source-connect: Socket was closed before connection completed for " 
		           << utils::to_string(conn->udp_source);
		close_source_connection(conn);
		return;
	}

	LOG(debug) << "source-connect: Connected to " << utils::to_string(conn->tcp_endpoint)
	           << " for " << utils::to_string(conn->udp_source);

	// Set connected flag before proceeding
	conn->is_connected = true;
	conn->invalid_header_count = 0;  // Reset invalid header counter on new connection
	
	// Verify socket is still open after setting connected flag (race condition check)
	if (!conn->socket.is_open()) {
		LOG(debug) << "source-connect: Socket closed immediately after connection for " 
		           << utils::to_string(conn->udp_source);
		conn->is_connected = false;
		close_source_connection(conn);
		return;
	}

	// Optimize TCP socket for UDP-over-TCP tunneling (TCP_NODELAY + large buffers)
	// This is critical for bandwidth performance - without TCP_NODELAY, Nagle's algorithm
	// causes significant bandwidth loss by batching small UDP packets
	utils::socket_optimize_for_tunnel(conn->socket);

	if (m_tcp_keep_alive_idle_time > 0) {
		try {
			LOG(debug) << "tcp-keepalive [" << utils::to_string(conn->socket.remote_endpoint())
			           << "]: idle=" << m_tcp_keep_alive_idle_time;
			utils::socket_set_keep_alive_idle(conn->socket, m_tcp_keep_alive_idle_time);
			conn->socket.set_option(asio::socket_base::keep_alive(true));
			conn->socket.set_option(asio::socket_base::linger(true, 0));
		} catch (const std::exception & e) {
			LOG(warning) << "source-connect: Failed to set keep-alive options: " << e.what();
			// Continue anyway - keep-alive is optional
		}
	}

	// Send routing ID if routing mode is enabled (server expects 2-byte big-endian port)
	if (m_routing_enabled) {
		LOG(debug) << "source-connect: Sending routing ID " << m_routing_id 
		           << " for " << utils::to_string(conn->udp_source);
		m_routing_id_buffer[0] = static_cast<uint8_t>((m_routing_id >> 8) & 0xFF);
		m_routing_id_buffer[1] = static_cast<uint8_t>(m_routing_id & 0xFF);
		asio::async_write(conn->socket, asio::buffer(m_routing_id_buffer),
		    asio::bind_executor(conn->strand,
		        [this, conn](const auto & ec, size_t length) {
			        do_source_routing_id_handler(conn, ec, length);
		        }));
		return;
	}

#if ENABLE_WEBSOCKET
	if (m_transport == utils::transport::websocket) {
		// Create WebSocket stream for this connection
		conn->ws_stream = std::make_unique<ws::stream<asio::ip::tcp::socket &>>(conn->socket);
		conn->ws_stream->binary(true);
		
		// Set suggested timeout settings for the websocket client
		conn->ws_stream->set_option(ws::stream_base::timeout::suggested(beast::role_type::client));
		
		// Modify the client handshake request headers
		conn->ws_stream->set_option(ws::stream_base::decorator([this](ws::request_type & req) {
			for (const auto & [key, value] : m_ws_headers)
				req.set(key, value);
		}));
		
		LOG(debug) << "source-connect: WebSocket handshake for " << utils::to_string(conn->udp_source);
		conn->ws_stream->async_handshake("example.com", "/",
		    asio::bind_executor(conn->strand,
		        [this, conn](const auto & ec) { do_source_ws_handshake_handler(conn, ec); }));
		return;
	}
#endif

	conn->invalid_header_count = 0;  // Reset invalid header counter before starting to receive

	// Double-check socket is still open and connected before starting operations
	// (might have been closed by another thread during connection setup)
	if (!conn->socket.is_open() || !conn->is_connected) {
		LOG(debug) << "source-connect: Socket closed during setup for " 
		           << utils::to_string(conn->udp_source);
		close_source_connection(conn);
		return;
	}

	// Start handling TCP packets for this connection
	do_source_recv_init(conn);

	// Send packet which was waiting for TCP connection
	if (conn->buffer_send_length > 0) {
		conn->send_in_progress = true;
		do_source_send_buffer(conn);
	}
}

auto udp2tcp::do_source_routing_id_handler(std::shared_ptr<source_connection> conn,
                                           const boost::system::error_code & ec, size_t length) -> void {
		if (ec) {
			LOG(error) << "source-routing-id [" << utils::to_string(conn->tcp_endpoint)
			           << "]: " << ec.message();
			close_source_connection(conn);
			return;
		}

	LOG(debug) << "source-routing-id: Sent " << length << " bytes for " << utils::to_string(conn->udp_source);

	conn->invalid_header_count = 0;  // Reset invalid header counter after routing ID sent

	// Double-check socket is still open and connected
	if (!conn->socket.is_open() || !conn->is_connected) {
		LOG(debug) << "source-routing-id: Socket closed after routing ID sent for " 
		           << utils::to_string(conn->udp_source);
		close_source_connection(conn);
		return;
	}

#if ENABLE_WEBSOCKET
	if (m_transport == utils::transport::websocket) {
		// Create WebSocket stream for this connection
		conn->ws_stream = std::make_unique<ws::stream<asio::ip::tcp::socket &>>(conn->socket);
		conn->ws_stream->binary(true);
		
		// Set suggested timeout settings for the websocket client
		conn->ws_stream->set_option(ws::stream_base::timeout::suggested(beast::role_type::client));
		
		// Modify the client handshake request headers
		conn->ws_stream->set_option(ws::stream_base::decorator([this](ws::request_type & req) {
			for (const auto & [key, value] : m_ws_headers)
				req.set(key, value);
		}));
		
		LOG(debug) << "source-routing-id: WebSocket handshake for " << utils::to_string(conn->udp_source);
		conn->ws_stream->async_handshake("example.com", "/",
		    asio::bind_executor(conn->strand,
		        [this, conn](const auto & ec) { do_source_ws_handshake_handler(conn, ec); }));
		return;
	}
#endif

	// Start handling TCP packets for this connection
	do_source_recv_init(conn);

	// Send packet which was waiting for TCP connection
	if (conn->buffer_send_length > 0) {
		conn->send_in_progress = true;
		do_source_send_buffer(conn);
	}
}

#if ENABLE_WEBSOCKET
auto udp2tcp::do_source_ws_handshake_handler(std::shared_ptr<source_connection> conn,
                                              const boost::system::error_code & ec) -> void {
	if (ec) {
		LOG(error) << "source-ws-handshake [" << utils::to_string(conn->tcp_endpoint)
		           << "]: " << ec.message();
		close_source_connection(conn);
		return;
	}

	LOG(debug) << "source-ws-handshake: Completed for " << utils::to_string(conn->udp_source);

	conn->invalid_header_count = 0;  // Reset invalid header counter on successful handshake

	// Double-check socket is still open and connected
	if (!conn->socket.is_open() || !conn->is_connected || !conn->ws_stream) {
		LOG(debug) << "source-ws-handshake: Socket closed after handshake for " 
		           << utils::to_string(conn->udp_source);
		close_source_connection(conn);
		return;
	}

	// Start handling TCP packets for this connection
	do_source_recv_init(conn);

	// Send packet which was waiting for TCP connection
	if (conn->buffer_send_length > 0) {
		conn->send_in_progress = true;
		do_source_send_buffer(conn);
	}
}
#endif

auto udp2tcp::do_source_send_buffer(std::shared_ptr<source_connection> conn) -> void {
	LOG(trace) << "source-send [" << utils::to_string(conn->udp_source) << "]: len=" << conn->buffer_send_length;
	
	// Verify connection is still valid before attempting to send (use atomic load)
		if (!conn->is_connected || !conn->socket.is_open()) {
		LOG(debug) << "source-send-buffer: Connection closed for " << utils::to_string(conn->udp_source)
		           << ", cannot send " << conn->buffer_send_length << " bytes";
		conn->send_in_progress = false;
		// Clear send buffer and queue
		conn->buffer_send_length = 0;
		while (!conn->send_queue.empty()) {
			conn->send_queue.pop();
		}
		return;
	}
	
	// TIMING: Ensure write start time is set (may be set earlier)
	if (conn->tcp_write_start.time_since_epoch().count() == 0) {
		conn->tcp_write_start = std::chrono::high_resolution_clock::now();
	}
	
	switch (m_transport) {
	case utils::transport::raw: {
		// Send payload with attached UDP header asynchronously
		conn->tcp_send_header = utils::ip::udp::header(conn->udp_source.port(), m_ep_udp_acc.port(),
		                              static_cast<uint16_t>(conn->buffer_send_length));
		const std::array<asio::const_buffer, 2> iovec{ 
			asio::buffer(&conn->tcp_send_header, sizeof(conn->tcp_send_header)),
			asio::buffer(conn->buffer_send, conn->buffer_send_length) 
		};
		asio::async_write(conn->socket, iovec,
		    asio::bind_executor(conn->strand,
		        [this, conn](const auto & ec, size_t length) { 
			        do_source_send_buffer_handler(conn, ec, length); 
		        }));
	} break;
#if ENABLE_WEBSOCKET
	case utils::transport::websocket:
		if (conn->ws_stream && conn->is_connected && conn->socket.is_open()) {
			conn->ws_stream->async_write(asio::buffer(conn->buffer_send, conn->buffer_send_length),
			    asio::bind_executor(conn->strand,
			        [this, conn](const auto & ec, size_t length) { 
				        do_source_send_buffer_handler(conn, ec, length); 
			        }));
		} else {
			LOG(debug) << "source-send-buffer: WebSocket stream not available for " 
			           << utils::to_string(conn->udp_source);
			conn->send_in_progress = false;
			conn->buffer_send_length = 0;
		}
		break;
#endif
	}
}

auto udp2tcp::do_source_send_buffer_handler(std::shared_ptr<source_connection> conn,
                                            const boost::system::error_code & ec, size_t length) -> void {
	// TIMING: Record TCP write completion
	auto write_complete = std::chrono::high_resolution_clock::now();
	conn->tcp_write_complete = write_complete;
	
	if (conn->tcp_write_start.time_since_epoch().count() > 0) {
		auto write_duration = std::chrono::duration_cast<std::chrono::microseconds>(
			write_complete - conn->tcp_write_start).count();
		
		if (conn->packet_arrival_time.time_since_epoch().count() > 0) {
			auto total_time = std::chrono::duration_cast<std::chrono::microseconds>(
				write_complete - conn->packet_arrival_time).count();
			LOG(debug) << "PACKET_TIMING [" << utils::to_string(conn->udp_source) 
			           << "]: packet_seq=" << conn->packet_sequence 
			           << " tcp_write_duration=" << write_duration << "us"
			           << " total_time=" << total_time << "us";
		} else {
			LOG(debug) << "PACKET_TIMING [" << utils::to_string(conn->udp_source) 
			           << "]: tcp_write_duration=" << write_duration << "us";
		}
	}
	
		conn->send_in_progress = false;
	conn->last_activity = std::chrono::steady_clock::now();

	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "source-send-buffer [" << utils::to_string(conn->udp_source) << "]: " << ec.message();
		// Connection failed - mark as disconnected
		close_source_connection(conn);
		// Clear queue since connection is lost
		while (!conn->send_queue.empty()) {
			conn->send_queue.pop();
		}
		return;
	}

	LOG(trace) << "source-send-buffer [" << utils::to_string(conn->udp_source) << "]: sent " << length << " bytes";

	// Process queued packets if any
	if (!conn->send_queue.empty()) {
		do_source_process_queue(conn);
	}
}

auto udp2tcp::do_source_process_queue(std::shared_ptr<source_connection> conn) -> void {
	if (conn->send_queue.empty()) {
		return;
	}

		if (!conn->is_connected || !conn->socket.is_open()) {
		LOG(debug) << "source-process-queue: Connection closed for " << utils::to_string(conn->udp_source)
		           << ", clearing queue (size: " << conn->send_queue.size() << ")";
		while (!conn->send_queue.empty()) {
			conn->send_queue.pop();
		}
		return;
	}

	// Get next packet from queue
	queued_packet pkt = std::move(conn->send_queue.front());
	conn->send_queue.pop();

	// TIMING: Calculate time in queue
	auto queue_process_start = std::chrono::high_resolution_clock::now();
	auto time_in_queue = std::chrono::duration_cast<std::chrono::microseconds>(
		queue_process_start - conn->queue_time).count();
	
	LOG(debug) << "PACKET_TIMING [" << utils::to_string(conn->udp_source) 
	           << "]: DEQUEUED after " << time_in_queue << "us in queue"
	           << " (remaining: " << conn->send_queue.size() << ")";

	// Copy data to send buffer
	std::copy(pkt.data.begin(), pkt.data.end(), conn->buffer_send.begin());
	conn->buffer_send_length = pkt.length;

	// TIMING: Record TCP write start for queued packet
	conn->tcp_write_start = std::chrono::high_resolution_clock::now();

	// Start async send
	conn->send_in_progress = true;
	do_source_send_buffer(conn);
}

auto udp2tcp::do_source_recv_init(std::shared_ptr<source_connection> conn) -> void {
	// Check if socket is open and connected before trying to read (use atomic load)
	if (!conn->socket.is_open() || !conn->is_connected) {
		LOG(debug) << "source-recv-init: Socket not open or not connected for " << utils::to_string(conn->udp_source);
		return;
	}
	
	// Double-check connection state right before starting async operation (race condition protection)
		if (!conn->is_connected || !conn->socket.is_open()) {
		LOG(debug) << "source-recv-init: Connection closed before starting receive for " 
		           << utils::to_string(conn->udp_source);
		return;
	}
	
	switch (m_transport) {
	case utils::transport::raw:
		do_source_recv(conn, sizeof(utils::ip::udp::header), true);
		break;
#if ENABLE_WEBSOCKET
	case utils::transport::websocket:
		do_source_ws_recv(conn);
		break;
#endif
	}
}

auto udp2tcp::do_source_recv(std::shared_ptr<source_connection> conn, std::size_t rlen, bool ctrl) -> void {
	// Check if socket is open and connected before trying to read (use atomic load)
	if (!conn->socket.is_open() || !conn->is_connected) {
		LOG(debug) << "source-recv: Socket not open or not connected for " << utils::to_string(conn->udp_source);
		return;
	}
	
	// Double-check connection state right before starting async operation (race condition protection)
		if (!conn->is_connected || !conn->socket.is_open()) {
		LOG(debug) << "source-recv: Connection closed before starting read for " 
		           << utils::to_string(conn->udp_source);
		return;
	}
	
	conn->buffer_recv.consume(conn->buffer_recv.size()); // Clear any previous data
	asio::async_read(
	    conn->socket, conn->buffer_recv, asio::transfer_exactly(rlen),
	    asio::bind_executor(conn->strand,
	        [this, conn, ctrl](const auto & ec, size_t length) { 
		        do_source_recv_handler(conn, ec, length, ctrl); 
	        }));
}

auto udp2tcp::do_source_recv_handler(std::shared_ptr<source_connection> conn,
                                     const boost::system::error_code & ec, size_t length, bool ctrl) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		if (ec == asio::error::eof || ec == asio::error::connection_reset) {
			LOG(debug) << "source-recv: Connection closed for " << utils::to_string(conn->udp_source);
			close_source_connection(conn);
			return;
		}
		LOG(error) << "source-recv [" << utils::to_string(conn->udp_source) << "]: " << ec.message();
		// Close socket if it's in a bad state (check error message for common socket errors)
		std::string error_msg = ec.message();
		if (error_msg.find("Bad file descriptor") != std::string::npos ||
		    error_msg.find("bad file descriptor") != std::string::npos ||
		    !conn->socket.is_open()) {
			LOG(debug) << "source-recv: Closing socket due to bad state for " << utils::to_string(conn->udp_source);
			close_source_connection(conn);
			return;
		}
		// Try to recover from error only if socket is still open
		if (conn->socket.is_open() && conn->is_connected) {
			do_source_recv_init(conn);
		}
		return;
	}

	conn->last_activity = std::chrono::steady_clock::now();
	LOG(trace) << "source-recv [" << utils::to_string(conn->udp_source) << "]: len=" << length;

	if (ctrl) {
		auto header = reinterpret_cast<const utils::ip::udp::header *>(conn->buffer_recv.data().data());
		if (!header->valid()) {
			conn->invalid_header_count++;
			LOG(warning) << "source-recv [" << utils::to_string(conn->udp_source) << "]: Invalid UDP header (count: " << conn->invalid_header_count << ")";
			
			// If too many consecutive invalid headers, close connection to force reconnect
			constexpr size_t MAX_INVALID_HEADERS = 5;
			if (conn->invalid_header_count >= MAX_INVALID_HEADERS) {
				LOG(warning) << "source-recv [" << utils::to_string(conn->udp_source) << "]: Too many invalid headers (" << conn->invalid_header_count 
				             << "), closing connection to force reconnect";
				close_source_connection(conn);
				return;
			}
			
			// Handle next TCP packet
			do_source_recv_init(conn);
			return;
		}
		
		// Reset invalid header counter on valid header
		if (conn->invalid_header_count > 0) {
			LOG(debug) << "source-recv [" << utils::to_string(conn->udp_source) << "]: Valid header received, resetting invalid header count";
			conn->invalid_header_count = 0;
		}
		
		// Check if the packet is a control packet
		if (header->m_length == 0) {
			// Handle next TCP packet
			do_source_recv_init(conn);
			return;
		}
		// Handle UDP packet payload
		do_source_recv(conn, header->m_length);
		return;
	}

	// CRITICAL: Route response back to correct UDP source for WireGuard compatibility
	if (conn->udp_source.port() != 0) {
		// Copy data to persistent buffer for async send
		auto data = conn->buffer_recv.data();
		conn->buffer_udp_send_length = asio::buffer_size(data);
		asio::buffer_copy(asio::buffer(conn->buffer_udp_send), data);
		m_socket_udp_acc.async_send_to(
		    asio::buffer(conn->buffer_udp_send, conn->buffer_udp_send_length), conn->udp_source,
		    [this, conn](const auto & ec, size_t length) { do_source_udp_send_handler(conn, ec, length); });
		return;
	}

	// Handle next TCP packet
	do_source_recv_init(conn);
}

auto udp2tcp::do_source_udp_send_handler(std::shared_ptr<source_connection> conn,
                                         const boost::system::error_code & ec, size_t length) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "source-udp-send [" << utils::to_string(conn->udp_source) << "]: " << ec.message();
	} else {
		LOG(trace) << "source-udp-send [" << utils::to_string(conn->udp_source) << "]: len=" << length;
	}

	// Handle next TCP packet
	do_source_recv_init(conn);
}

#if ENABLE_WEBSOCKET
auto udp2tcp::do_source_ws_recv(std::shared_ptr<source_connection> conn) -> void {
	// Check if socket is open and connected before trying to read (use atomic load)
	if (!conn->socket.is_open() || !conn->is_connected || !conn->ws_stream) {
		LOG(debug) << "source-ws-recv: Socket not open, not connected, or no ws_stream for " << utils::to_string(conn->udp_source);
		return;
	}
	
	conn->ws_buffer_recv.clear();
	conn->ws_stream->async_read(conn->ws_buffer_recv,
	    asio::bind_executor(conn->strand,
	        [this, conn](const auto & ec, size_t length) { 
		        do_source_ws_recv_handler(conn, ec, length); 
	        }));
}

auto udp2tcp::do_source_ws_recv_handler(std::shared_ptr<source_connection> conn,
                                        const boost::system::error_code & ec, size_t length) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		if (ec == asio::error::eof || ec == asio::error::connection_reset) {
			LOG(debug) << "source-ws-recv: Connection closed for " << utils::to_string(conn->udp_source);
			close_source_connection(conn);
			return;
		}
		LOG(error) << "source-ws-recv [" << utils::to_string(conn->udp_source) << "]: " << ec.message();
		// Close socket if it's in a bad state (check error message for common socket errors)
		std::string error_msg = ec.message();
		if (error_msg.find("Bad file descriptor") != std::string::npos ||
		    error_msg.find("bad file descriptor") != std::string::npos ||
		    !conn->socket.is_open() || !conn->ws_stream) {
			LOG(debug) << "source-ws-recv: Closing socket due to bad state for " << utils::to_string(conn->udp_source);
			close_source_connection(conn);
			return;
		}
		// Try to recover from error only if socket is still open
		if (conn->socket.is_open() && conn->is_connected && conn->ws_stream) {
			do_source_ws_recv(conn);
		}
		return;
	}

	conn->last_activity = std::chrono::steady_clock::now();
	LOG(trace) << "source-ws-recv [" << utils::to_string(conn->udp_source) << "]: len=" << length;

	// CRITICAL: Route response back to correct UDP source for WireGuard compatibility
	if (conn->udp_source.port() != 0) {
		// Copy data to persistent buffer for async send
		auto data = conn->ws_buffer_recv.data();
		conn->buffer_udp_send_length = asio::buffer_size(data);
		asio::buffer_copy(asio::buffer(conn->buffer_udp_send), data);
		m_socket_udp_acc.async_send_to(
		    asio::buffer(conn->buffer_udp_send, conn->buffer_udp_send_length), conn->udp_source,
		    [this, conn](const auto & ec, size_t length) { do_source_ws_udp_send_handler(conn, ec, length); });
		return;
	}

	// Handle next TCP packet
	do_source_ws_recv(conn);
}

auto udp2tcp::do_source_ws_udp_send_handler(std::shared_ptr<source_connection> conn,
                                            const boost::system::error_code & ec, size_t length) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "source-ws-udp-send [" << utils::to_string(conn->udp_source) << "]: " << ec.message();
	} else {
		LOG(trace) << "source-ws-udp-send [" << utils::to_string(conn->udp_source) << "]: len=" << length;
	}

	// Handle next TCP packet
	do_source_ws_recv(conn);
}
#endif

auto udp2tcp::do_cleanup_init() -> void {
	// Run cleanup every 30 seconds
	m_cleanup_timer.expires_after(std::chrono::seconds(30));
	m_cleanup_timer.async_wait([this](const auto & ec) { do_cleanup_handler(ec); });
}

auto udp2tcp::do_cleanup_handler(const boost::system::error_code & ec) -> void {
	if (ec) {
		if (ec == asio::error::operation_aborted)
			return;
		LOG(error) << "cleanup: " << ec.message();
		return;
	}

	auto now = std::chrono::steady_clock::now();
	auto timeout = std::chrono::seconds(CONNECTION_IDLE_TIMEOUT);

	std::vector<std::string> to_remove;
	{
		// Lock to protect map access
		std::lock_guard<std::mutex> lock(m_connections_mutex);
		
		for (auto & [key, conn] : m_source_connections) {
			// Don't remove connections with pending sends
			if (conn->send_in_progress || !conn->send_queue.empty()) {
				continue;
			}
			
			auto idle_time = now - conn->last_activity;
			if (idle_time > timeout) {
				LOG(debug) << "cleanup: Removing idle connection for " << key;
				close_source_connection(conn);
				to_remove.push_back(key);
			}
		}

		// Erase while holding the lock
		for (const auto & key : to_remove) {
			m_source_connections.erase(key);
		}
		
		if (!to_remove.empty()) {
			LOG(debug) << "cleanup: Removed " << to_remove.size() << " idle connections (remaining: " 
			           << m_source_connections.size() << ")";
		}
	}

	// Reschedule cleanup
	do_cleanup_init();
}

auto udp2tcp::do_warmup_init() -> void {
	LOG(debug) << "warmup: Starting connection warmup (pre-establishing TCP connections)";
	// Wait a short time for UDP socket to be fully ready, then send first warmup packet
	m_warmup_timer.expires_after(std::chrono::milliseconds(100));
	m_warmup_timer.async_wait([this](const auto & ec) {
		if (!ec) {
			do_warmup_send(1);
		}
	});
}

auto udp2tcp::do_warmup_send(int packet_num) -> void {
	if (packet_num > 3) {
		// Warmup complete - clean up sockets after a delay
		LOG(debug) << "warmup: Completed (sent " << (packet_num - 1) << " packets)";
		m_warmup_timer.expires_after(std::chrono::seconds(2));
		m_warmup_timer.async_wait([this](const auto &) {
			// Clear warmup sockets after connections are established
			m_warmup_sockets.clear();
		});
		return;
	}

	// Create a UDP socket to send warmup packet to tunnel endpoint
	// This will trigger connection establishment
	try {
		auto warmup_socket = std::make_shared<asio::ip::udp::socket>(m_ioc);
		warmup_socket->open(m_ep_udp_acc.protocol());
		
		// Create a dummy packet payload
		const std::string warmup_data = "WARMUP";
		asio::ip::udp::endpoint target_ep = m_ep_udp_acc;
		
		// Bind to any available port (let OS choose)
		asio::ip::udp::endpoint source_ep(asio::ip::address_v4::loopback(), 0);
		warmup_socket->bind(source_ep);
		
		// Get the actual bound port
		try {
			source_ep = warmup_socket->local_endpoint();
		} catch (const std::exception &) {
			// Fallback if local_endpoint() fails
		}
		
		// Keep socket alive during async operation
		m_warmup_sockets.push_back(warmup_socket);
		
		LOG(debug) << "warmup: Sending packet " << packet_num << " to " 
		           << utils::to_string(target_ep) << " from " << utils::to_string(source_ep);
		
		// Create buffer that persists during async operation
		auto warmup_buffer = std::make_shared<std::string>(warmup_data);
		
		warmup_socket->async_send_to(
			asio::buffer(*warmup_buffer),
			target_ep,
			[this, packet_num, warmup_socket, warmup_buffer](const auto & ec, size_t length) {
				do_warmup_handler(ec, length, packet_num);
			});
	} catch (const std::exception & e) {
		LOG(warning) << "warmup: Failed to send packet " << packet_num << ": " << e.what();
		// Continue with next packet after delay
		m_warmup_timer.expires_after(std::chrono::milliseconds(200));
		m_warmup_timer.async_wait([this, packet_num](const auto & ec) {
			if (!ec) {
				do_warmup_send(packet_num + 1);
		}
		});
	}
}

auto udp2tcp::do_warmup_handler(const boost::system::error_code & ec, size_t length, int packet_num) -> void {
	if (ec) {
		LOG(debug) << "warmup: Packet " << packet_num << " send result: " << ec.message();
	} else {
		LOG(debug) << "warmup: Packet " << packet_num << " sent (" << length << " bytes)";
	}
	
	// Wait a bit before sending next packet (200ms delay)
	m_warmup_timer.expires_after(std::chrono::milliseconds(200));
	m_warmup_timer.async_wait([this, packet_num](const auto & timer_ec) {
		if (!timer_ec) {
			do_warmup_send(packet_num + 1);
		}
	});
}

#if ENABLE_NGROK
auto udp2tcp_dest_provider_ngrok::tcp_dest_ep() -> asio::ip::tcp::endpoint {
	if (!m_endpoint_filter_id.empty()) {
		LOG(debug) << "tcp-provider-ngrok: id=" << m_endpoint_filter_id;
		for (const auto & ep : m_client.endpoints())
			if (ep.id == m_endpoint_filter_id)
				return { ep.address(), ep.port };
		throw std::runtime_error("Endpoint '" + m_endpoint_filter_id + "' not found");
	}
	if (!m_endpoint_filter_uri.empty()) {
		LOG(debug) << "tcp-provider-ngrok: uri=" << m_endpoint_filter_uri;
		auto regex = std::regex(m_endpoint_filter_uri, std::regex::icase);
		for (const auto & ep : m_client.endpoints())
			if (std::regex_match(ep.uri(), regex))
				return { ep.address(), ep.port };
		throw std::runtime_error("Endpoint matching '" + m_endpoint_filter_uri + "' not found");
	}
	throw std::runtime_error("Endpoint filter not set");
}
#endif

}; // namespace wg::tunnel
