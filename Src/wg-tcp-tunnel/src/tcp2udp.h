// wg-tcp-tunnel - tcp2udp.h
// SPDX-FileCopyrightText: 2023-2025 Arkadiusz Bokowy and contributors
// SPDX-License-Identifier: MIT

#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <string>
#include <utility>

#include <boost/asio.hpp>
#if ENABLE_TLS
#	include <boost/asio/ssl.hpp>
#endif
#if ENABLE_WEBSOCKET
#	include <boost/beast/websocket.hpp>
#endif
#if ENABLE_TLS && ENABLE_WEBSOCKET
#	include <boost/beast/ssl.hpp>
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
using std::size_t;

class tcp2udp {
public:
	// Type alias for UDP routing map: maps UDP port -> UDP endpoint
	using udp_routing_map_t = std::map<uint16_t, asio::ip::udp::endpoint>;

	// Constructor for single UDP destination (legacy mode)
	tcp2udp(asio::io_context & ioc, asio::ip::tcp::endpoint ep_tcp_acc,
	        asio::ip::udp::endpoint ep_udp_dest)
	    : m_io_context(ioc), m_ep_tcp_acc(std::move(ep_tcp_acc)),
	      m_ep_udp_dest(std::move(ep_udp_dest)), m_tcp_acceptor(ioc, m_ep_tcp_acc),
	      m_routing_enabled(false) {}

	// Constructor for multiple UDP destinations (routing mode)
	// Clients must send 2-byte big-endian UDP port identifier at connection start
	tcp2udp(asio::io_context & ioc, asio::ip::tcp::endpoint ep_tcp_acc,
	        udp_routing_map_t udp_routing_map)
	    : m_io_context(ioc), m_ep_tcp_acc(std::move(ep_tcp_acc)),
	      m_udp_routing_map(std::move(udp_routing_map)), m_tcp_acceptor(ioc, m_ep_tcp_acc),
	      m_routing_enabled(true) {}

	~tcp2udp() = default;

	// Check if routing mode is enabled (multiple UDP destinations)
	auto is_routing_enabled() const -> bool { return m_routing_enabled; }

	// Lookup UDP endpoint by port number (for routing mode)
	auto lookup_udp_endpoint(uint16_t port) const -> std::pair<bool, asio::ip::udp::endpoint> {
		if (!m_routing_enabled) {
			return { true, m_ep_udp_dest };
		}
		auto it = m_udp_routing_map.find(port);
		if (it != m_udp_routing_map.end()) {
			return { true, it->second };
		}
		return { false, asio::ip::udp::endpoint() };
	}

	auto run(utils::transport transport) -> void;

	auto keep_alive_app(int idle_time) -> void { m_app_keep_alive_idle_time = idle_time; }
	auto keep_alive_tcp(int idle_time) -> void { m_tcp_keep_alive_idle_time = idle_time; }
#if ENABLE_TLS
	auto tls_config(utils::tls_config config) -> void { m_tls_config = std::move(config); }
#endif
#if ENABLE_WEBSOCKET
	auto ws_headers(utils::http::headers headers) { m_ws_headers = std::move(headers); }
#endif

private:
	union tcp {
		class session {
		public:
			// Constructor for legacy mode (immediate UDP connection)
			session(tcp2udp & tcp2udp, asio::ip::tcp::socket socket)
			    : m_tcp2udp(tcp2udp), m_socket(std::move(socket)), 
			      m_socket_udp_dest(tcp2udp.m_io_context),
			      m_routing_enabled(tcp2udp.is_routing_enabled()),
			      m_udp_connected(false) {
				// Save remote endpoint, with error handling
				try {
					m_socket_ep_remote = m_socket.remote_endpoint();
				} catch (const std::exception &) {
					// Socket might be closed, use default endpoint
					m_socket_ep_remote = asio::ip::tcp::endpoint();
				}
				// In legacy mode, connect immediately
				if (!m_routing_enabled) {
				m_socket_udp_dest.connect(tcp2udp.m_ep_udp_dest);
					m_udp_connected = true;
				}
			}

		protected:
			auto to_string(bool verbose = false) -> std::string;

			// Connect to UDP endpoint after reading 2-byte port identifier (routing mode)
			auto connect_udp(uint16_t port) -> bool {
				auto [found, endpoint] = m_tcp2udp.lookup_udp_endpoint(port);
				if (!found) {
					return false;
				}
				m_socket_udp_dest.connect(endpoint);
				m_udp_connected = true;
				return true;
			}

			tcp2udp & m_tcp2udp;
			asio::ip::tcp::socket m_socket;
			asio::ip::udp::socket m_socket_udp_dest;
			// Saved remote endpoint of the TCP socket, so we can get
			// the address after the socket is disconnected
			asio::ip::tcp::endpoint m_socket_ep_remote;
			// Whether routing mode is enabled
			bool m_routing_enabled;
			// Whether UDP socket is connected
			bool m_udp_connected;
		};

		class session_raw : public session, public std::enable_shared_from_this<session_raw> {
		public:
			session_raw(tcp2udp & tcp2udp, asio::ip::tcp::socket socket)
			    : session(tcp2udp, std::move(socket)) {}

			auto run() -> void;

		private:
			// Read 2-byte routing identifier (routing mode only)
			auto do_read_routing_id() -> void;
			auto do_read_routing_id_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_send_init() -> void;
			auto do_send(size_t rlen, bool ctrl = false) -> void;
			auto do_send_handler(const boost::system::error_code & ec, size_t length, bool ctrl)
			    -> void;
			auto do_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_recv() -> void;
			auto do_recv_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_tcp_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			asio::streambuf m_buffer_send;
			std::array<char, 65536> m_buffer_recv;
			// Buffer for async UDP send (must persist during async op)
			std::array<char, 65536> m_buffer_udp_send;
			size_t m_buffer_udp_send_length = 0;
			// Header buffer for async TCP send (must persist during async op)
			utils::ip::udp::header m_tcp_send_header{ 0, 0, 0 };
			size_t m_tcp_recv_length = 0;
			bool m_initialized = false;
			// Buffer for 2-byte routing identifier
			std::array<uint8_t, 2> m_routing_id_buffer;
		};

#if ENABLE_WEBSOCKET
		class session_ws : public session, public std::enable_shared_from_this<session_ws> {
		public:
			session_ws(tcp2udp & tcp2udp, asio::ip::tcp::socket socket)
			    : session(tcp2udp, std::move(socket)), m_ws(m_socket),
			      m_ws_headers(tcp2udp.m_ws_headers) {}

			auto run() -> void;

		private:
			auto do_accept() -> void;
			auto do_accept_handler(const boost::system::error_code & ec) -> void;

			// Read 2-byte routing identifier from first WebSocket message (routing mode only)
			auto do_read_routing_id() -> void;
			auto do_read_routing_id_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_send() -> void;
			auto do_send_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_recv() -> void;
			auto do_recv_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_ws_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			ws::stream<asio::ip::tcp::socket &> m_ws;
			utils::http::headers & m_ws_headers;
			beast::flat_buffer m_buffer_send;
			std::array<char, 65536> m_buffer_recv;
			// Buffer for async UDP send (must persist during async op)
			std::array<char, 65536> m_buffer_udp_send;
			size_t m_buffer_udp_send_length = 0;
			size_t m_ws_recv_length = 0;
			// Buffer for 2-byte routing identifier
			beast::flat_buffer m_routing_id_buffer;
		};
#endif

#if ENABLE_TLS
		// TLS session - uses SSL stream over TCP socket
		class session_tls : public std::enable_shared_from_this<session_tls> {
		public:
			session_tls(tcp2udp & tcp2udp, asio::ip::tcp::socket socket, ssl::context & ssl_ctx)
			    : m_tcp2udp(tcp2udp),
			      m_ssl_stream(std::move(socket), ssl_ctx),
			      m_socket_udp_dest(tcp2udp.m_io_context),
			      m_socket_ep_remote(m_ssl_stream.lowest_layer().remote_endpoint()),
			      m_routing_enabled(tcp2udp.is_routing_enabled()),
			      m_udp_connected(false) {
				// In legacy mode, connect immediately
				if (!m_routing_enabled) {
				m_socket_udp_dest.connect(tcp2udp.m_ep_udp_dest);
					m_udp_connected = true;
				}
			}

			auto run() -> void;

		private:
			auto to_string(bool verbose = false) -> std::string;
			auto do_handshake() -> void;
			auto do_handshake_handler(const boost::system::error_code & ec) -> void;

			// Connect to UDP endpoint after reading 2-byte port identifier (routing mode)
			auto connect_udp(uint16_t port) -> bool {
				auto [found, endpoint] = m_tcp2udp.lookup_udp_endpoint(port);
				if (!found) {
					return false;
				}
				m_socket_udp_dest.connect(endpoint);
				m_udp_connected = true;
				return true;
			}

			// Read 2-byte routing identifier (routing mode only)
			auto do_read_routing_id() -> void;
			auto do_read_routing_id_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_send_init() -> void;
			auto do_send(size_t rlen, bool ctrl = false) -> void;
			auto do_send_handler(const boost::system::error_code & ec, size_t length, bool ctrl)
			    -> void;
			auto do_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_recv() -> void;
			auto do_recv_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_tls_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			tcp2udp & m_tcp2udp;
			ssl::stream<asio::ip::tcp::socket> m_ssl_stream;
			asio::ip::udp::socket m_socket_udp_dest;
			asio::ip::tcp::endpoint m_socket_ep_remote;
			bool m_routing_enabled;
			bool m_udp_connected;
			asio::streambuf m_buffer_send;
			std::array<char, 65536> m_buffer_recv;
			std::array<char, 65536> m_buffer_udp_send;
			size_t m_buffer_udp_send_length = 0;
			utils::ip::udp::header m_tcp_send_header{ 0, 0, 0 };
			size_t m_tcp_recv_length = 0;
			bool m_initialized = false;
			// Buffer for 2-byte routing identifier
			std::array<uint8_t, 2> m_routing_id_buffer;
		};

#if ENABLE_WEBSOCKET
		// WSS session - WebSocket over TLS
		class session_wss : public std::enable_shared_from_this<session_wss> {
		public:
			session_wss(tcp2udp & tcp2udp, asio::ip::tcp::socket socket, ssl::context & ssl_ctx)
			    : m_tcp2udp(tcp2udp),
			      m_ssl_stream(std::move(socket), ssl_ctx),
			      m_ws(m_ssl_stream),
			      m_socket_udp_dest(tcp2udp.m_io_context),
			      m_socket_ep_remote(m_ssl_stream.lowest_layer().remote_endpoint()),
			      m_ws_headers(tcp2udp.m_ws_headers),
			      m_routing_enabled(tcp2udp.is_routing_enabled()),
			      m_udp_connected(false) {
				// In legacy mode, connect immediately
				if (!m_routing_enabled) {
				m_socket_udp_dest.connect(tcp2udp.m_ep_udp_dest);
					m_udp_connected = true;
				}
			}

			auto run() -> void;

		private:
			auto to_string(bool verbose = false) -> std::string;
			auto do_tls_handshake() -> void;
			auto do_tls_handshake_handler(const boost::system::error_code & ec) -> void;

			// Connect to UDP endpoint after reading 2-byte port identifier (routing mode)
			auto connect_udp(uint16_t port) -> bool {
				auto [found, endpoint] = m_tcp2udp.lookup_udp_endpoint(port);
				if (!found) {
					return false;
				}
				m_socket_udp_dest.connect(endpoint);
				m_udp_connected = true;
				return true;
			}

			auto do_accept() -> void;
			auto do_accept_handler(const boost::system::error_code & ec) -> void;

			// Read 2-byte routing identifier from first WebSocket message (routing mode only)
			auto do_read_routing_id() -> void;
			auto do_read_routing_id_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_send() -> void;
			auto do_send_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_udp_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			auto do_recv() -> void;
			auto do_recv_handler(const boost::system::error_code & ec, size_t length) -> void;
			auto do_ws_send_handler(const boost::system::error_code & ec, size_t length) -> void;

			tcp2udp & m_tcp2udp;
			ssl::stream<asio::ip::tcp::socket> m_ssl_stream;
			ws::stream<ssl::stream<asio::ip::tcp::socket> &> m_ws;
			asio::ip::udp::socket m_socket_udp_dest;
			asio::ip::tcp::endpoint m_socket_ep_remote;
			utils::http::headers & m_ws_headers;
			bool m_routing_enabled;
			bool m_udp_connected;
			beast::flat_buffer m_buffer_send;
			std::array<char, 65536> m_buffer_recv;
			std::array<char, 65536> m_buffer_udp_send;
			size_t m_buffer_udp_send_length = 0;
			size_t m_ws_recv_length = 0;
			// Buffer for 2-byte routing identifier
			beast::flat_buffer m_routing_id_buffer;
		};
#endif // ENABLE_WEBSOCKET
#endif // ENABLE_TLS
	};

	auto do_accept() -> void;
	auto do_accept_handler(const boost::system::error_code & ec, asio::ip::tcp::socket peer)
	    -> void;

	asio::io_context & m_io_context;
	asio::ip::tcp::endpoint m_ep_tcp_acc;
	asio::ip::udp::endpoint m_ep_udp_dest;
	// UDP routing map for multiple destinations (routing mode)
	udp_routing_map_t m_udp_routing_map;
	asio::ip::tcp::acceptor m_tcp_acceptor;
	// Whether routing mode is enabled (multiple UDP destinations)
	bool m_routing_enabled = false;
	// Transport protocol used for the TCP connection
	utils::transport m_transport = utils::transport::raw;
	// Application keep-alive idle time in seconds, 0 to disable
	int m_app_keep_alive_idle_time = 0;
	// TCP keep-alive idle time in seconds, 0 to disable
	int m_tcp_keep_alive_idle_time = 0;
#if ENABLE_TLS
	// TLS configuration
	utils::tls_config m_tls_config;
	// SSL context for TLS sessions
	std::unique_ptr<ssl::context> m_ssl_ctx;
	// Initialize SSL context
	auto init_ssl_context() -> bool;
#endif
#if ENABLE_WEBSOCKET
	// List of WebSocket custom headers used during the handshake
	utils::http::headers m_ws_headers;
#endif
};

}; // namespace wg::tunnel
