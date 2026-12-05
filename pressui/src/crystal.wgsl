struct Glass {
    // Physical pixel rectangle: x, y, width, height.
    rect: vec4<f32>,
    // Linear RGBA supplied by the press program.
    color: vec4<f32>,
    // Outward bevel width, corner radius, pixels/point, unused.
    params: vec4<f32>,
    // Physical framebuffer width and height.
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> glass: Glass;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0)
    );
    let uv = corners[index];
    let pixel = glass.rect.xy + uv * glass.rect.zw;
    var ndc = pixel / glass.screen.xy * 2.0 - 1.0;
    ndc.y = -ndc.y;

    var out: VertexOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn rounded_box_sdf(p: vec2<f32>, size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p - size * 0.5) - (size * 0.5 - vec2<f32>(radius));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// A directional, linear environment: each bevel bends toward a different
// part of the light field. The small RGB IOR spread creates restrained
// dispersion without turning the surface into a rainbow gradient.
fn environment(ray: vec3<f32>) -> vec3<f32> {
    let horizon = clamp(0.46 + ray.y * 0.46, 0.0, 1.0);
    let sky = mix(
        vec3<f32>(0.018, 0.028, 0.060),
        vec3<f32>(0.68, 0.82, 1.0),
        horizon,
    );
    let side = clamp(0.5 + ray.x * 0.58, 0.0, 1.0);
    let lateral = mix(vec3<f32>(0.82, 0.92, 1.0), vec3<f32>(1.0, 0.88, 0.74), side);

    // A soft key light above and to the left. Its direction stays fixed, so
    // opposite sides naturally receive different refracted highlights.
    let key = normalize(vec3<f32>(-0.55, 0.72, 0.42));
    let glint = pow(max(dot(ray, key), 0.0), 42.0);
    return sky * lateral + vec3<f32>(1.0, 0.93, 0.82) * glint * 0.9;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let size = glass.rect.zw;
    let p = in.uv * size;
    let radius = min(glass.params.y, min(size.x, size.y) * 0.5);
    if rounded_box_sdf(p, size, radius) > 0.0 {
        discard;
    }

    let left = p.x;
    let right = size.x - p.x;
    let top = p.y;
    let bottom = size.y - p.y;
    let nearest = min(min(left, right), min(top, bottom));
    let bevel = max(1.0, min(glass.params.x, min(size.x, size.y) * 0.25));
    let inward = clamp(nearest / bevel, 0.0, 1.0);
    let edge = 1.0 - inward;

    // The face remains level. Each of the four sides slopes *outward*, and
    // corners combine their two outward axes. Positive Z points to the viewer.
    var normal = vec3<f32>(0.0, 0.0, 1.0);
    if edge > 0.0 {
        var slope = vec2<f32>(0.0);
        if left < bevel {
            slope.x = slope.x - (1.0 - left / bevel);
        }
        if right < bevel {
            slope.x = slope.x + (1.0 - right / bevel);
        }
        if top < bevel {
            slope.y = slope.y - (1.0 - top / bevel);
        }
        if bottom < bevel {
            slope.y = slope.y + (1.0 - bottom / bevel);
        }
        normal = normalize(vec3<f32>(slope * 0.82, 1.0));
    }

    // Air -> crystal. Slightly different IORs for red, green, and blue make
    // the refracted key light disperse along the four outward facets.
    let incident = vec3<f32>(0.0, 0.0, -1.0);
    let ray_red = refract(incident, normal, 1.0 / 1.435);
    let ray_green = refract(incident, normal, 1.0 / 1.450);
    let ray_blue = refract(incident, normal, 1.0 / 1.465);
    let transmission = vec3<f32>(
        environment(ray_red).r,
        environment(ray_green).g,
        environment(ray_blue).b,
    );

    let to_light = normalize(vec3<f32>(-0.45, -0.6, 0.9));
    let linear_light = max(dot(normal, to_light), 0.0);
    let fresnel = 0.035 + 0.965 * pow(1.0 - max(normal.z, 0.0), 3.5);

    let face = glass.color.rgb * (0.94 + linear_light * 0.06);
    let transmitted = mix(glass.color.rgb, transmission, 0.28 + fresnel * 0.44);
    let beveled = transmitted + vec3<f32>(linear_light * edge * 0.18);
    var rgb = mix(beveled, face, inward);

    // A narrow inner rim and a cool/warm edge tint make the four sloping
    // sides readable even when the underlying background is nearly black.
    let rim = (1.0 - smoothstep(0.0, 2.2, nearest)) * 0.24;
    let dispersion = transmission - vec3<f32>(dot(transmission, vec3<f32>(0.333)));
    rgb = rgb + vec3<f32>(rim) + dispersion * edge * 0.14;

    let alpha = clamp(glass.color.a * mix(0.70 + edge * 0.30, 1.0, inward), 0.0, 1.0);
    // egui-wgpu's pipeline expects premultiplied alpha.
    return vec4<f32>(rgb * alpha, alpha);
}
