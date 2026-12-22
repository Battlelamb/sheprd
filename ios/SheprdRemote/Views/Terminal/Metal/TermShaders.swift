import Metal

/// The Labs terminal renderer's one pipeline (`TermRenderer`): every
/// background, glyph, decoration, and the cursor is an instanced quad, in
/// pixels, drawn in order in a single draw call.
///
/// Compiled from source when the renderer starts, once per launch, rather
/// than by Xcode: building `.metal` files needs the Metal Toolchain, a
/// separate download that CI's Xcode lacks.
@MainActor
enum TermShaders {
    private static var compiled: MTLLibrary?

    static func library(on device: MTLDevice) throws -> MTLLibrary {
        if let compiled, compiled.device === device { return compiled }
        let library = try device.makeLibrary(source: source, options: nil)
        compiled = library
        return library
    }

    static let source = """
    #include <metal_stdlib>
    using namespace metal;

    struct TermQuad {
        float2 origin;     // top left, in pixels
        float2 size;       // in pixels
        float4 color;      // straight alpha
        float2 uvOrigin;   // in atlas pixels
        float2 uvSize;
        uint mode;         // 0 fill, 1 tinted mask, 2 color glyph (emoji)
    };

    struct TermUniforms {
        float2 viewport;   // drawable size in pixels
        float scroll;      // pixels the rows move up, for smooth scrolling
        float2 atlas;      // atlas size in pixels
    };

    struct TermVertexOut {
        float4 position [[position]];
        float4 color;
        float2 uv;
        uint mode [[flat]];
    };

    vertex TermVertexOut term_vertex(uint vertexID [[vertex_id]],
                                     uint instanceID [[instance_id]],
                                     const device TermQuad *quads [[buffer(0)]],
                                     constant TermUniforms &uniforms [[buffer(1)]]) {
        TermQuad quad = quads[instanceID];
        float2 corner = float2(vertexID & 1, vertexID >> 1);
        float2 pixel = quad.origin + corner * quad.size - float2(0, uniforms.scroll);
        float2 clip = pixel / uniforms.viewport * float2(2, -2) + float2(-1, 1);
        TermVertexOut out;
        out.position = float4(clip, 0, 1);
        out.color = quad.color;
        out.uv = (quad.uvOrigin + corner * quad.uvSize) / uniforms.atlas;
        out.mode = quad.mode;
        return out;
    }

    fragment float4 term_fragment(TermVertexOut in [[stage_in]],
                                  texture2d<float> atlas [[texture(0)]]) {
        constexpr sampler nearest(filter::nearest, address::clamp_to_edge);
        if (in.mode == 0) {
            return float4(in.color.rgb * in.color.a, in.color.a);
        }
        float4 texel = atlas.sample(nearest, in.uv);
        if (in.mode == 2) {
            // Already premultiplied color; faint text fades it.
            return texel * in.color.a;
        }
        float coverage = texel.a * in.color.a;
        return float4(in.color.rgb * coverage, coverage);
    }
    """
}
