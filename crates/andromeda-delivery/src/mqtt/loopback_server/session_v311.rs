//! One MQTT 3.1.1 session of the loopback server.

use crate::mqtt::loopback_server::{Publishes, Seen, Turn};
use bytes::BytesMut;
use rumqttc::{ConnAck, ConnectReturnCode, Packet, PubAck, QoS, SubAck, SubscribeReasonCode, mqttbytes::Error as PacketError};
use std::{future::pending, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// The packet the server writes back for `packet`, if any.
fn answer(packet: &Packet) -> Option<Packet> {
    match packet {
        Packet::Connect(_) => Some(Packet::ConnAck(ConnAck::new(ConnectReturnCode::Success, false))),
        Packet::Subscribe(subscribe) => Some(Packet::SubAck(SubAck::new(
            subscribe.pkid,
            subscribe.filters.iter().map(|_| SubscribeReasonCode::Success(QoS::AtMostOnce)).collect(),
        ))),
        Packet::Publish(publish) => (publish.qos == QoS::AtLeastOnce).then(|| Packet::PubAck(PubAck::new(publish.pkid))),
        Packet::PingReq => Some(Packet::PingResp),
        Packet::ConnAck(_)
        | Packet::PubAck(_)
        | Packet::PubRec(_)
        | Packet::PubRel(_)
        | Packet::PubComp(_)
        | Packet::SubAck(_)
        | Packet::Unsubscribe(_)
        | Packet::UnsubAck(_)
        | Packet::PingResp
        | Packet::Disconnect => None,
    }
}

/// The turn a session treating publishes as `publishes` takes on `packet`,
/// counting it in `seen`.
fn turn(packet: &Packet, seen: &Seen, publishes: Publishes) -> Turn<Packet> {
    match packet {
        Packet::Publish(publish) => {
            seen.publish(publish.payload.len());
            publishes.on_publish(answer(packet))
        }
        Packet::Disconnect => {
            seen.disconnect();
            Turn::Answer(None)
        }
        Packet::Connect(_)
        | Packet::ConnAck(_)
        | Packet::PubAck(_)
        | Packet::PubRec(_)
        | Packet::PubRel(_)
        | Packet::PubComp(_)
        | Packet::Subscribe(_)
        | Packet::SubAck(_)
        | Packet::Unsubscribe(_)
        | Packet::UnsubAck(_)
        | Packet::PingReq
        | Packet::PingResp => Turn::Answer(answer(packet)),
    }
}

/// Serve one session: accept every connect and subscription, answer every
/// ping, and treat each publish as `publishes` says, counting what is read in
/// `seen`.
pub(super) async fn serve(mut stream: TcpStream, seen: Arc<Seen>, publishes: Publishes) {
    let mut buffer = BytesMut::new();
    loop {
        match stream.read_buf(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        loop {
            let packet = match Packet::read(&mut buffer, usize::MAX) {
                Ok(packet) => packet,
                Err(PacketError::InsufficientBytes(_)) => break,
                Err(_) => return,
            };
            let reply = match turn(&packet, &seen, publishes) {
                Turn::Answer(reply) => reply,
                Turn::StopReading => return pending().await,
            };
            if let Some(reply) = reply {
                let mut written = BytesMut::new();
                reply.write(&mut written, usize::MAX).expect("the reply is written");
                if stream.write_all(&written).await.is_err() {
                    return;
                }
            }
        }
    }
}
