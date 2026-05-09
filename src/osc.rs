use rosc::{encoder, OscMessage, OscPacket, OscType};
use std::net::{SocketAddr, UdpSocket};

pub struct OscClient {
    socket: UdpSocket,
    addr: SocketAddr,
}

impl OscClient {
    pub fn new(port: u16) -> Result<Self, String> {
        let socket = UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("Failed to bind UDP socket: {}", e))?;
        let addr: SocketAddr = format!("127.0.0.1:{}", port)
            .parse()
            .map_err(|e| format!("Failed to parse OSC addr: {}", e))?;
        println!("[OSC] Client ready, target={}", addr);
        Ok(Self { socket, addr })
    }

    pub fn send_chatbox(&self, text: &str) -> Result<(), String> {
        let msg = OscPacket::Message(OscMessage {
            addr: "/chatbox/input".to_string(),
            args: vec![
                OscType::String(text.to_string()),
                OscType::Bool(true),
                OscType::Bool(false),
            ],
        });
        let buf = encoder::encode(&msg)
            .map_err(|e| format!("Failed to encode OSC message: {}", e))?;
        self.socket
            .send_to(&buf, self.addr)
            .map_err(|e| format!("Failed to send OSC: {}", e))?;
        println!("[OSC] /chatbox/input -> {:?}", text);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn set_typing(&self, typing: bool) -> Result<(), String> {
        let msg = OscPacket::Message(OscMessage {
            addr: "/chatbox/typing".to_string(),
            args: vec![OscType::Bool(typing)],
        });
        let buf = encoder::encode(&msg)
            .map_err(|e| format!("Failed to encode OSC message: {}", e))?;
        self.socket
            .send_to(&buf, self.addr)
            .map_err(|e| format!("Failed to send OSC: {}", e))?;
        Ok(())
    }
}
