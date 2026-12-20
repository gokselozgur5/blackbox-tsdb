use std::io;
use std::net::TcpStream;
use std::os::fd::AsRawFd;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[cfg(target_os = "macos")]
type Nfds = u32;
#[cfg(not(target_os = "macos"))]
type Nfds = usize;

const POLLIN: i16 = 0x0001;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;
#[cfg(target_os = "linux")]
const POLLRDHUP: i16 = 0x2000;
#[cfg(not(target_os = "linux"))]
const POLLRDHUP: i16 = 0;

extern "C" {
    fn poll(fds: *mut PollFd, nfds: Nfds, timeout: i32) -> i32;
}

/// Returns true when the peer has hung up, even if unread bytes remain.
#[allow(unsafe_code)]
pub fn peer_hung_up(stream: &TcpStream) -> io::Result<bool> {
    let mut fd = PollFd {
        fd: stream.as_raw_fd(),
        events: POLLIN | POLLERR | POLLHUP | POLLRDHUP,
        revents: 0,
    };
    let rc = unsafe { poll(&mut fd, 1, 25) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd.revents & (POLLHUP | POLLERR | POLLNVAL | POLLRDHUP) != 0)
}
