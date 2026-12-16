use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::time::Duration;

use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

use crate::protocol::{PacketHeader, PacketType, DEFAULT_PORT, HEADER_SIZE};

#[derive(Debug, Clone)]
pub struct UsbAdapterInfo {
    #[allow(dead_code)]
    pub friendly_name: String,
    #[allow(dead_code)]
    pub description: String,
    pub ip: Ipv4Addr,
    pub is_apple_usb: bool,
}

/// Detect active Apple Mobile Device Ethernet (iPhone USB Tethering) adapter.
/// Strict USB-only: ignores Wi-Fi adapters and prefers Apple USB Ethernet (172.20.10.x).
pub fn detect_iphone_usb_adapter() -> Option<UsbAdapterInfo> {
    let mut candidates = list_usb_candidate_adapters();
    candidates.sort_by_key(|a| (!a.is_apple_usb, a.ip.octets()[0] != 172));
    candidates.into_iter().next()
}

pub fn list_usb_candidate_adapters() -> Vec<UsbAdapterInfo> {
    let mut results = Vec::new();
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 16 * 1024;
    let mut buffer = vec![0u8; buf_len as usize];

    unsafe {
        let mut ret = GetAdaptersAddresses(
            AF_INET.0 as u32,
            flags,
            None,
            Some(buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut buf_len,
        );
        if ret == ERROR_BUFFER_OVERFLOW.0 {
            buffer.resize(buf_len as usize, 0);
            ret = GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut buf_len,
            );
        }
        if ret != 0 {
            return results;
        }

        let mut ptr = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !ptr.is_null() {
            let adapter = &*ptr;
            // OperStatus == 1 means IfOperStatusUp
            if adapter.OperStatus.0 == 1 {
                let desc = wide_ptr_to_string(adapter.Description.0);
                let name = wide_ptr_to_string(adapter.FriendlyName.0);
                let desc_lower = desc.to_lowercase();
                let name_lower = name.to_lowercase();

                let is_apple_usb = desc_lower.contains("apple mobile device ethernet")
                    || desc_lower.contains("apple")
                    || name_lower.contains("iphone");

                let is_wifi = desc_lower.contains("wi-fi")
                    || desc_lower.contains("wifi")
                    || desc_lower.contains("wireless")
                    || desc_lower.contains("802.11");

                let is_usb_tether = is_apple_usb
                    || (!is_wifi
                        && (desc_lower.contains("usb") || desc_lower.contains("rndis") || desc_lower.contains("ncm")));

                let mut unicast = adapter.FirstUnicastAddress;
                while !unicast.is_null() {
                    let ua = &*unicast;
                    if !ua.Address.lpSockaddr.is_null() {
                        let sa = &*ua.Address.lpSockaddr;
                        if sa.sa_family == AF_INET {
                            let sin = &*(ua.Address.lpSockaddr as *const SOCKADDR_IN);
                            let addr_u32 = u32::from_be(sin.sin_addr.S_un.S_addr);
                            let ip = Ipv4Addr::from(addr_u32);
                            let is_iphone_subnet = ip.octets()[0] == 172 && ip.octets()[1] == 20 && ip.octets()[2] == 10;

                            if !ip.is_loopback() && (is_usb_tether || is_iphone_subnet) {
                                results.push(UsbAdapterInfo {
                                    friendly_name: name.clone(),
                                    description: desc.clone(),
                                    ip,
                                    is_apple_usb: is_apple_usb || is_iphone_subnet,
                                });
                            }
                        }
                    }
                    unicast = ua.Next;
                }
            }
            ptr = adapter.Next;
        }
    }

    results
}

unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    String::from_utf16_lossy(slice)
}

/// Bind TCP listener strictly on the USB adapter IPv4 address.
pub fn bind_usb_listener(ip: Ipv4Addr, port: u16) -> io::Result<TcpListener> {
    let addr = SocketAddrV4::new(ip, if port == 0 { DEFAULT_PORT } else { port });
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

pub fn configure_low_latency_stream(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    Ok(())
}

pub fn send_packet(
    stream: &mut TcpStream,
    packet_type: PacketType,
    flags: u8,
    timestamp_us: u64,
    payload: &[u8],
) -> io::Result<()> {
    let header = PacketHeader {
        packet_type,
        flags,
        payload_len: payload.len() as u32,
        timestamp_us,
    };
    stream.write_all(&header.encode())?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    Ok(())
}

pub fn try_read_packet(stream: &mut TcpStream) -> io::Result<Option<(PacketHeader, Vec<u8>)>> {
    let mut hdr_buf = [0u8; HEADER_SIZE];
    match stream.read_exact(&mut hdr_buf) {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::WouldBlock
                || e.kind() == io::ErrorKind::TimedOut =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    }

    let header = match PacketHeader::decode(&hdr_buf) {
        Some(h) => h,
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid Novastream packet magic",
            ));
        }
    };

    if header.payload_len > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Packet payload too large",
        ));
    }

    let mut payload = vec![0u8; header.payload_len as usize];
    if !payload.is_empty() {
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.read_exact(&mut payload)?;
        stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    }

    Ok(Some((header, payload)))
}
