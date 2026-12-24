//! 어느 프로세스가 어느 포트를 열고 기다리는지 읽는다. 관리자 권한이 필요 없다.

use std::collections::HashMap;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

/// PID마다 연 포트. 작은 것부터 놓이고, IPv4와 IPv6에 함께 연 것은 하나로 센다.
pub fn listening() -> Result<HashMap<u32, Vec<u16>>> {
    let mut out: HashMap<u32, Vec<u16>> = HashMap::new();
    for r in rows::<MIB_TCPROW_OWNER_PID>(AF_INET)? {
        out.entry(r.dwOwningPid).or_default().push(port(r.dwLocalPort));
    }
    for r in rows::<MIB_TCP6ROW_OWNER_PID>(AF_INET6)? {
        out.entry(r.dwOwningPid).or_default().push(port(r.dwLocalPort));
    }
    for ports in out.values_mut() {
        ports.sort_unstable();
        ports.dedup();
    }
    Ok(out)
}

/// 아래 두 바이트에 네트워크 순서로 들어 있다.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

/// 표는 개수(u32) 뒤에 줄이 이어지는 모양이다. 두 줄 모두 4바이트 정렬이라 사이에 빈 곳이 없다.
fn rows<T: Copy>(family: u16) -> Result<Vec<T>> {
    const { assert!(align_of::<T>() == 4) };
    let mut buffer = vec![0u32; 4096];
    for _ in 0..5 {
        let mut bytes = (buffer.len() * 4) as u32;
        // SAFETY: 버퍼의 실제 크기를 함께 넘긴다.
        let status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut bytes,
                0,
                u32::from(family),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            buffer.resize(bytes as usize / 4 + 1024, 0);
            continue;
        }
        if status != NO_ERROR {
            bail!("열린 포트를 읽지 못했습니다({status})");
        }
        let fits = (buffer.len() - 1) * 4 / size_of::<T>();
        let count = (buffer[0] as usize).min(fits);
        // SAFETY: `count`는 버퍼 안에 들어가는 만큼으로 줄였고 정렬은 위에서 확인했다.
        return Ok(unsafe { std::slice::from_raw_parts(buffer[1..].as_ptr().cast::<T>(), count) }.to_vec());
    }
    bail!("열린 포트가 계속 늘어 읽지 못했습니다");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 이_프로세스가_연_포트를_찾는다() {
        let four = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let six = std::net::TcpListener::bind("[::1]:0").unwrap();
        let mine = listening().unwrap().remove(&std::process::id()).unwrap();
        for l in [four, six] {
            assert!(mine.contains(&l.local_addr().unwrap().port()));
        }
    }
}
