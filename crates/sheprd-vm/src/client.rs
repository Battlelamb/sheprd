//! The app's side of the service: typed requests and events over XPC.

use crate::{
    Error, Result,
    protocol::{Event, Reply, Request},
    xpc::{Connection, Incoming, Message},
};
use objc2::{rc::Retained, runtime::AnyObject};
use std::os::fd::OwnedFd;

/// What the service tells the app unasked.
pub enum News {
    Event {
        event: Event,
        surface: Option<Retained<AnyObject>>,
        picture: Option<Vec<u8>>,
    },
    /// The service exited, and every machine with it. A request starts it
    /// again, unless the connection is `closed`.
    Lost { closed: bool },
}

#[derive(Clone)]
pub struct Client(Connection);

impl Client {
    /// Connects to `service`. `heard` runs on the main queue.
    pub fn open(service: &str, heard: impl Fn(News) + 'static) -> Result<Self> {
        Connection::open(service, move |incoming| match incoming {
            Incoming::Lost { closed } => heard(News::Lost { closed }),
            Incoming::Message(message) => {
                match message.body() {
                    Ok(event) => heard(News::Event {
                        event,
                        surface: message.surface(),
                        picture: message.picture().map(<[u8]>::to_vec),
                    }),
                    Err(error) => tracing::warn!(%error, "Unreadable machine service event"),
                }
                // A frame waits for this before the next is sent.
                if let Some(reply) = message.reply(&Reply::Done) {
                    reply.send_reply();
                }
            }
        })
        .map(Self)
    }

    /// Sends what needs no answer, such as a key.
    pub fn send(&self, request: &Request) {
        match Message::new(request) {
            Ok(message) => self.0.send(&message),
            Err(error) => tracing::warn!(%error, "Cannot write a machine service request"),
        }
    }

    /// Sends `request`; `done` gets the answer, and a socket it came with, on
    /// the main queue.
    pub fn request(
        &self,
        request: &Request,
        done: impl FnOnce(Result<(Reply, Option<OwnedFd>)>) + 'static,
    ) {
        match Message::new(request) {
            Ok(message) => self.0.request(&message, move |answer| done(read(answer))),
            Err(error) => done(Err(error)),
        }
    }

    pub fn close(&self) {
        self.0.close();
    }
}

fn read(answer: Result<Message>) -> Result<(Reply, Option<OwnedFd>)> {
    let message = answer?;
    match message.body()? {
        Reply::Refused { message } => Err(Error::Refused(message)),
        reply => Ok((reply, message.socket())),
    }
}
