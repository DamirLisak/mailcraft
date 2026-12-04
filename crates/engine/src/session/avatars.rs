//! People's photos in their avatars' place (issue #223), asked of the user's own servers, kept in
//! memory, and noted as they're drawn for the session to ask after as the frame ends.

use super::*;

pub mod photos;

pub use photos::card_photo;
