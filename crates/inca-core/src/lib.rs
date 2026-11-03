//! Inca engine: scene graph with construction history, polygon kernel, curves, materials,
//! animation, undo, MEL, file IO and a CPU path tracer. No GUI code lives here.

pub mod booleans;
pub mod curves;
pub mod math;
pub mod text;
pub mod mesh;
pub(crate) mod bevel_uv_template;
pub mod kernel;
pub mod ops;
pub mod params;
pub mod primitives;
pub mod anim;
pub mod graph;
pub mod layer_io;
pub mod expr;
pub mod materials;
pub mod sky;
pub mod sys;
pub mod scene;
pub mod movie;
pub mod io;
pub mod commands;
pub mod mel;
pub mod render;
pub mod selection;
pub mod uv;
pub mod rig;
pub mod deformers;
pub mod skin;
pub mod dynamics;
pub mod maya;
pub mod fbx;
pub mod hik;
pub use inca_mesh;
