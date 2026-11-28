use bevy::pbr::{ExtendedMaterial, MaterialExtension, OpaqueRendererMethod};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

pub type SurfaceMaterial = ExtendedMaterial<StandardMaterial, SurfaceDetail>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct SurfaceDetail {
    #[uniform(100)]
    water: u32,
}

impl MaterialExtension for SurfaceDetail {
    fn fragment_shader() -> ShaderRef {
        "embedded://genesis_viewer/surface.wgsl".into()
    }
}

pub fn material(water: bool) -> SurfaceMaterial {
    SurfaceMaterial {
        base: StandardMaterial {
            opaque_render_method: OpaqueRendererMethod::Forward,
            perceptual_roughness: if water { 0.34 } else { 0.91 },
            reflectance: if water { 0.47 } else { 0.22 },
            ..default()
        },
        extension: SurfaceDetail {
            water: u32::from(water),
        },
    }
}
