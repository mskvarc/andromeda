//! One MQTT 5 session of the loopback server.

use crate::mqtt::loopback_server::{Publishes, Seen, Turn};
use bytes::{Buf, BytesMut};
use rumqttc::v5::mqttbytes::{
    Error as PacketError,
    QoS,
    v5::{ConnAck, ConnAckProperties, ConnectReturnCode, Packet, PingResp, PubAck, SubAck, SubscribeReasonCode},
};
use std::{future::pending, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// The first byte of a DISCONNECT: packet type 14, no flags.
const DISCONNECT: u8 = 0xE0;

/// A CONNACK accepting the session and announcing `announced` as the largest
/// packet the server accepts.
const fn connack(announced: u32) -> ConnAck {
    ConnAck {
        session_present: false,
        code: ConnectReturnCode::Success,
        properties: Some(ConnAckProperties {
            session_expiry_interval: None,
            receive_max: None,
            max_qos: None,
            retain_available: None,
            max_packet_size: Some(announced),
            assigned_client_identifier: None,
            topic_alias_max: None,
            reason_string: None,
            user_properties: Vec::new(),
            wildcard_subscription_available: None,
            subscription_identifiers_available: None,
            shared_subscription_available: None,
            server_keep_alive: None,
            response_information: None,
            server_reference: None,
            authentication_method: None,
            authentication_data: None,
        }),
    }
}

/// The packet a server announcing `announced` writes back for `packet`, if
/// any.
fn answer(packet: &Packet, announced: u32) -> Option<Packet> {
    match packet {
        Packet::Connect(..) => Some(Packet::ConnAck(connack(announced))),
        Packet::Subscribe(subscribe) => Some(Packet::SubAck(SubAck {
            pkid: subscribe.pkid,
            return_codes: subscribe.filters.iter().map(|_| SubscribeReasonCode::Success(QoS::AtMostOnce)).collect(),
            properties: None,
        })),
        Packet::Publish(publish) => (publish.qos == QoS::AtLeastOnce).then(|| Packet::PubAck(PubAck::new(publish.pkid, None))),
        Packet::PingReq(_) => Some(Packet::PingResp(PingResp)),
        Packet::Auth(_)
        | Packet::ConnAck(_)
        | Packet::PubAck(_)
        | Packet::PingResp(_)
        | Packet::SubAck(_)
        | Packet::PubRec(_)
        | Packet::PubRel(_)
        | Packet::PubComp(_)
        | Packet::Unsubscribe(_)
        | Packet::UnsubAck(_)
        | Packet::Disconnect(_) => None,
    }
}

/// The turn a session announcing `announced` and treating publishes as
/// `publishes` takes on `packet`, counting it in `seen`.
fn turn(packet: &Packet, seen: &Seen, announced: u32, publishes: Publishes) -> Turn<Packet> {
    match packet {
        Packet::Publish(publish) => {
            seen.publish(publish.payload.len());
            publishes.on_publish(answer(packet, announced))
        }
        Packet::Disconnect(_) => {
            seen.disconnect();
            Turn::Answer(None)
        }
        Packet::Auth(_)
        | Packet::Connect(..)
        | Packet::ConnAck(_)
        | Packet::PubAck(_)
        | Packet::PingReq(_)
        | Packet::PingResp(_)
        | Packet::Subscribe(_)
        | Packet::SubAck(_)
        | Packet::PubRec(_)
        | Packet::PubRel(_)
        | Packet::PubComp(_)
        | Packet::Unsubscribe(_)
        | Packet::UnsubAck(_) => Turn::Answer(answer(packet, announced)),
    }
}

/// Serve one session as the 3.1.1 server does, announcing `announced` as the
/// largest packet the server accepts.
pub(super) async fn serve(mut stream: TcpStream, seen: Arc<Seen>, announced: u32, publishes: Publishes) {
    let mut buffer = BytesMut::new();
    loop {
        match stream.read_buf(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        loop {
            // A DISCONNECT with reason code 0x00 and no properties has a
            // Remaining Length of 0 (MQTT 5.0 section 3.14.2.1), which the
            // packet reader refuses as a missing payload.
            if buffer.starts_with(&[DISCONNECT, 0x00]) {
                buffer.advance(2);
                seen.disconnect();
                continue;
            }
            let packet = match Packet::read(&mut buffer, None) {
                Ok(packet) => packet,
                Err(PacketError::InsufficientBytes(_)) => break,
                Err(_) => return,
            };
            let reply = match turn(&packet, &seen, announced, publishes) {
                Turn::Answer(reply) => reply,
                Turn::StopReading => return pending().await,
            };
            if let Some(reply) = reply {
                let mut written = BytesMut::new();
                reply.write(&mut written, None).expect("the reply is written");
                if stream.write_all(&written).await.is_err() {
                    return;
                }
            }
        }
    }
}
