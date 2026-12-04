//! The pictures the mail list draws where a row's initials circle would be: the people's photos
//! ([`photos`], a contact's or their organisation's, asked of the user's own servers), and — a
//! fork patch, declined upstream — the senders' domains' website icons ([`icons`], asked of each
//! sender's own web server only, once the user turned the setting on). Both kept in memory, both
//! noted as they're drawn for the session to ask after as the frame ends.

use super::*;

pub mod icons;
pub mod photos;

pub use icons::domain_of;
pub use photos::card_photo;
