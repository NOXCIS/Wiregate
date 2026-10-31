// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Native ICMP echo and traceroute.
//!
//! The minimal WireGate image deliberately ships no `ping`/`traceroute`
//! binaries. Linux ping sockets (`SOCK_DGRAM` + `IPPROTO_ICMP[V6]`) let an
//! unprivileged process send echo requests as long as the kernel's
//! `ping_group_range` allows its group, which is how the Python server used
//! `icmplib`. This module implements the same capability without spawning a
//! process or requiring `CAP_NET_RAW`.

use std::io;
use std::mem::{size_of, zeroed};
use std::net::{IpAddr, SocketAddr};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct PingOutcome {
    pub min_rtt: f64,
    pub avg_rtt: f64,
    pub max_rtt: f64,
    pub sent: u32,
    pub received: u32,
}

#[derive(Debug, Clone)]
pub struct TraceHop {
    pub hop: u32,
    pub address: Option<IpAddr>,
    pub rtt_ms: Option<f64>,
}

struct SocketGuard(RawFd);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

fn icmp_protocol(address: IpAddr) -> (libc::c_int, libc::c_int, u8, u8) {
    match address {
        IpAddr::V4(_) => (libc::AF_INET, libc::IPPROTO_ICMP, 8, 0),
        IpAddr::V6(_) => (libc::AF_INET6, libc::IPPROTO_ICMPV6, 128, 129),
    }
}

fn sockaddr_for(address: SocketAddr) -> (libc::sockaddr_storage, libc::socklen_t) {
    let mut storage: libc::sockaddr_storage = unsafe { zeroed() };
    match address {
        SocketAddr::V4(address) => {
            let sockaddr = unsafe { &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in) };
            sockaddr.sin_family = libc::AF_INET as libc::sa_family_t;
            sockaddr.sin_port = address.port().to_be();
            sockaddr.sin_addr.s_addr = u32::from_ne_bytes(address.ip().octets());
            (storage, size_of::<libc::sockaddr_in>() as libc::socklen_t)
        }
        SocketAddr::V6(address) => {
            let sockaddr = unsafe { &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in6) };
            sockaddr.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sockaddr.sin6_port = address.port().to_be();
            sockaddr.sin6_addr.s6_addr = address.ip().octets();
            sockaddr.sin6_scope_id = address.scope_id();
            (storage, size_of::<libc::sockaddr_in6>() as libc::socklen_t)
        }
    }
}

fn bind_source(fd: RawFd, source: IpAddr) -> io::Result<()> {
    let sockaddr = SocketAddr::new(source, 0);
    let (storage, length) = sockaddr_for(sockaddr);
    let result = unsafe { libc::bind(fd, &storage as *const _ as *const libc::sockaddr, length) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn set_ttl(fd: RawFd, address: IpAddr, ttl: u8) -> io::Result<()> {
    let value = ttl as libc::c_int;
    let (level, option) = match address {
        IpAddr::V4(_) => (libc::IPPROTO_IP, libc::IP_TTL),
        IpAddr::V6(_) => (libc::IPPROTO_IPV6, libc::IPV6_UNICAST_HOPS),
    };
    let result = unsafe {
        libc::setsockopt(
            fd,
            level,
            option,
            &value as *const _ as *const libc::c_void,
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn set_timeout(fd: RawFd, timeout: Duration) -> io::Result<()> {
    let value = libc::timeval {
        tv_sec: timeout.as_secs() as libc::time_t,
        tv_usec: timeout.subsec_micros() as libc::suseconds_t,
    };
    let result = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &value as *const _ as *const libc::c_void,
            size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn open_socket(
    destination: IpAddr,
    source: Option<IpAddr>,
    timeout: Duration,
    ttl: Option<u8>,
) -> io::Result<SocketGuard> {
    let (domain, protocol, _, _) = icmp_protocol(destination);
    let fd = unsafe { libc::socket(domain, libc::SOCK_DGRAM, protocol) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let guard = SocketGuard(fd);
    set_timeout(fd, timeout)?;
    if let Some(ttl) = ttl {
        set_ttl(fd, destination, ttl)?;
    }
    if let Some(source) = source {
        bind_source(fd, source)?;
    }
    Ok(guard)
}

/// Build an ICMP echo request. Ping sockets let the kernel fill in the
/// checksum (and, for IPv4, the identifier), so both are left zero.
fn echo_packet(destination: IpAddr, sequence: u16, payload_len: usize) -> Vec<u8> {
    let (_, _, request_type, _) = icmp_protocol(destination);
    let identifier = (std::process::id() & 0xffff) as u16;
    let mut packet = vec![0u8; 8 + payload_len];
    packet[0] = request_type;
    packet[1] = 0;
    packet[4..6].copy_from_slice(&identifier.to_be_bytes());
    packet[6..8].copy_from_slice(&sequence.to_be_bytes());
    for (index, byte) in packet[8..].iter_mut().enumerate() {
        *byte = (index & 0xff) as u8;
    }
    packet
}

fn send_echo(fd: RawFd, destination: IpAddr, packet: &[u8]) -> io::Result<()> {
    let (storage, length) = sockaddr_for(SocketAddr::new(destination, 0));
    let result = unsafe {
        libc::sendto(
            fd,
            packet.as_ptr() as *const libc::c_void,
            packet.len(),
            0,
            &storage as *const _ as *const libc::sockaddr,
            length,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn receive_echo(
    fd: RawFd,
    destination: IpAddr,
    sequence: u16,
) -> io::Result<Option<(IpAddr, f64)>> {
    let (_, _, _, reply_type) = icmp_protocol(destination);
    let mut buffer = [0u8; 2048];
    let mut storage: libc::sockaddr_storage = unsafe { zeroed() };
    let mut length = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    let started = Instant::now();
    let received = unsafe {
        libc::recvfrom(
            fd,
            buffer.as_mut_ptr() as *mut libc::c_void,
            buffer.len(),
            0,
            &mut storage as *mut _ as *mut libc::sockaddr,
            &mut length,
        )
    };
    if received < 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ) {
            return Ok(None);
        }
        return Err(error);
    }
    let rtt = started.elapsed().as_secs_f64() * 1000.0;
    if received < 8 || buffer[0] != reply_type {
        return Ok(None);
    }
    let reply_sequence = u16::from_be_bytes([buffer[6], buffer[7]]);
    if reply_sequence != sequence {
        return Ok(None);
    }
    let address = match storage.ss_family as libc::c_int {
        libc::AF_INET => {
            let sockaddr = unsafe { &*(&storage as *const _ as *const libc::sockaddr_in) };
            Some(IpAddr::V4(std::net::Ipv4Addr::from(
                sockaddr.sin_addr.s_addr.to_ne_bytes(),
            )))
        }
        libc::AF_INET6 => {
            let sockaddr = unsafe { &*(&storage as *const _ as *const libc::sockaddr_in6) };
            Some(IpAddr::V6(std::net::Ipv6Addr::from(
                sockaddr.sin6_addr.s6_addr,
            )))
        }
        _ => None,
    };
    Ok(address.map(|address| (address, rtt)))
}

fn ping_blocking(
    destination: IpAddr,
    count: u8,
    source: Option<IpAddr>,
    timeout: Duration,
) -> io::Result<PingOutcome> {
    let socket = open_socket(destination, source, timeout, None)?;
    let mut sent = 0u32;
    let mut received = 0u32;
    let mut rtts = Vec::new();
    for sequence in 0..count as u16 {
        let packet = echo_packet(destination, sequence, 56);
        sent += 1;
        send_echo(socket.0, destination, &packet)?;
        if let Some((_, rtt)) = receive_echo(socket.0, destination, sequence)? {
            received += 1;
            rtts.push(rtt);
        }
    }
    let min = rtts.iter().copied().fold(f64::INFINITY, f64::min);
    let max = rtts.iter().copied().fold(0.0, f64::max);
    let avg = if rtts.is_empty() {
        0.0
    } else {
        rtts.iter().sum::<f64>() / rtts.len() as f64
    };
    Ok(PingOutcome {
        min_rtt: if rtts.is_empty() { 0.0 } else { min },
        avg_rtt: avg,
        max_rtt: max,
        sent,
        received,
    })
}

/// Send `count` ICMP echo requests, returning RTT statistics.
pub async fn ping(
    destination: IpAddr,
    count: u8,
    source: Option<IpAddr>,
    timeout: Duration,
) -> Result<PingOutcome, String> {
    tokio::task::spawn_blocking(move || ping_blocking(destination, count, source, timeout))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn traceroute_blocking(
    destination: IpAddr,
    max_hops: u8,
    timeout: Duration,
) -> io::Result<Vec<TraceHop>> {
    let mut hops = Vec::new();
    for ttl in 1..=max_hops {
        let socket = open_socket(destination, None, timeout, Some(ttl))?;
        let packet = echo_packet(destination, ttl as u16, 32);
        send_echo(socket.0, destination, &packet)?;
        match receive_echo(socket.0, destination, ttl as u16)? {
            Some((address, rtt)) => {
                hops.push(TraceHop {
                    hop: ttl as u32,
                    address: Some(address),
                    rtt_ms: Some(rtt),
                });
                break;
            }
            None => hops.push(TraceHop {
                hop: ttl as u32,
                address: None,
                rtt_ms: None,
            }),
        }
    }
    Ok(hops)
}

/// Probe hops with increasing IP TTL. A reply marks the destination hop.
pub async fn traceroute(
    destination: IpAddr,
    max_hops: u8,
    timeout: Duration,
) -> Result<Vec<TraceHop>, String> {
    tokio::task::spawn_blocking(move || traceroute_blocking(destination, max_hops, timeout))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_packet_shape() {
        let packet = echo_packet("10.0.0.1".parse().unwrap(), 7, 16);
        assert_eq!(packet.len(), 24);
        assert_eq!(packet[0], 8);
        assert_eq!(u16::from_be_bytes([packet[6], packet[7]]), 7);
    }
}
