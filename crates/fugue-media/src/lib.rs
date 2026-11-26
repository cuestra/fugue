//! Media for Fugue: the content-addressed asset store, audio signal path and
//! device/network adapters (DESIGN.md §11–§12).
//!
//! Audio is deliberately outside the control executor. A processor sees a
//! borrowed block of planar `f32` samples and cannot allocate; the asset store
//! provides verified bytes for a loader or an offline renderer.

pub mod asset;

pub use asset::{AssetError, AssetId, AssetKind, AssetManifest, AssetStore, VerifiedAsset};
