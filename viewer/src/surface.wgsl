#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::globals,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> water: u32;

fn hash(cell: vec2<f32>) -> f32 {
    let q = fract(vec3<f32>(cell.xyx) * vec3<f32>(0.1031, 0.1099, 0.1173));
    let p = q + dot(q, q.yzx + 31.32);
    return fract((p.x + p.y) * p.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(cell), hash(cell + vec2<f32>(1.0, 0.0)), w.x),
        mix(hash(cell + vec2<f32>(0.0, 1.0)), hash(cell + 1.0), w.x),
        w.y
    );
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var pbr = pbr_input_from_standard_material(in, front);
    let p = in.world_position.xyz;
    if water == 1u {
        let liquid = pbr.material.base_color.a;
        let ice_color = vec3<f32>(0.51, 0.73, 0.81);
        let t = globals.time;
        let warp = noise(p.xz * 0.54) * 3.2;
        let slow = sin(dot(p.xz, vec2<f32>(1.8, 3.1)) - t * 1.4 + warp);
        let cross = sin(dot(p.xz, vec2<f32>(-3.5, 1.9)) + t * 1.8 - 0.7 * warp);
        let fine = sin(dot(p.xz, vec2<f32>(3.7, -8.4)) - t * 2.1 + warp);
        pbr.N = normalize(pbr.N + liquid * vec3<f32>(0.065 * cross, 0.0, 0.09 * slow + 0.025 * fine));
        let sheen = pow(1.0 - clamp(dot(pbr.N, pbr.V), 0.0, 1.0), 3.0);
        let ripple = 0.97 + 0.033 * slow + 0.026 * cross + 0.015 * fine;
        let depth = in.uv.x;
        let salt = in.uv.y;
        let shoal = 1.0 - smoothstep(0.04, mix(1.3, 2.8, salt), depth);
        let shallow_color = mix(vec3<f32>(0.15, 0.36, 0.24), vec3<f32>(0.07, 0.43, 0.40), salt);
        let bed_tint = mix(pbr.material.base_color.rgb, shallow_color, 0.49 * shoal);
        let waterline = 0.10 + 0.13 * slow + 0.06 * cross;
        let breakers = (1.0 - smoothstep(0.06, 0.21, abs(depth - waterline)))
            * smoothstep(0.42, 0.74, noise(p.xz * 3.6 + vec2<f32>(t * 0.19, -t * 0.14)));
        let foam = breakers * (0.11 + salt * 0.36);
        let reflected_sky = vec3<f32>(0.10, 0.20, 0.27);
        let water_color = mix(bed_tint * ripple + sheen * reflected_sky, vec3<f32>(0.71, 0.83, 0.80), foam);
        let frost = 0.89 + noise(p.xz * 7.0) * 0.20;
        pbr.material.base_color = vec4<f32>(mix(ice_color * frost, water_color, liquid), 1.0);
    } else {
        let top = abs(pbr.world_normal.y);
        let ground_variation = noise(p.xz * 2.8);
        let grain = noise((p.xz + vec2<f32>(p.y, -p.y)) * 14.0);
        let strata_height = p.y + 0.12 * sin(p.x * 0.48) + 0.11 * noise(p.xz * 1.8);
        let bands = sin(strata_height * 12.0) * 0.65 + sin(strata_height * 30.0) * 0.35;
        let stratum = 0.88 + bands * 0.12;
        let brightness = mix(stratum, 0.81 + 0.27 * ground_variation, top) + (grain - 0.5) * 0.16;
        pbr.material.base_color = vec4<f32>(
            pbr.material.base_color.rgb * brightness,
            pbr.material.base_color.a
        );
    }
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr, apply_pbr_lighting(pbr));
    return out;
}
