//! One query per screen. Each returns a self-contained, comparable snapshot
//! (`PartialEq`), so the UI can swap it in only when something really changed.

pub mod overview;
