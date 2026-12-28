//! Unified batched analytical SDF UI shader.
//!
//! Draws rounded rectangles (all/top/bottom corners), concentric outlines,
//! circles, full/partial rings & arcs, oriented lines & rotated rects,
//! antialiased triangles, soft rounded drop shadows, and SDF atlas shapes
//! with exact 1-physical-pixel analytical antialiasing — while passing normal
//! raylib textured quads (fonts, images, gradients) through untouched so an
//! entire UI frame batches with zero extra shader switches or Panfrost stalls.
//!
//! Per-shape parameters ride on `rlgl`'s existing vertex buffer attributes
//! (`vertexPosition.z` = mode, `vertexTexCoord` = local pixel coordinates or
//! texture UV, `vertexNormal` = 3 shape floats) with zero extra VBOs or
//! per-shape uniform updates.

use raylib_sys as ffi;
use std::ffi::CString;

/// Mode values encoded in `vertexPosition.z`.
///
/// Raylib's `rlVertex2f` writes `currentDepth`, which starts at `-1.0` and
/// slowly creeps toward `0.0` (`+1/20000` per `rlEnd`), so `(-3.5, 0.25]` is
/// reserved exclusively for normal textured passthrough quads.
pub(crate) const MODE_ROUND_BOX: f32 = 0.5;
pub(crate) const MODE_ROUND_BOX_TOP: f32 = 1.0;
pub(crate) const MODE_ROUND_BOX_BOTTOM: f32 = 1.5;
pub(crate) const MODE_TRIANGLE: f32 = 2.0;
pub(crate) const MODE_ARC: f32 = 2.5;
pub(crate) const MODE_SDF_TEX: f32 = 3.0;
/// Outlined rounded box / full ring: encode `MODE_OUTLINE_BASE + stroke_px`.
pub(crate) const MODE_OUTLINE_BASE: f32 = 4.0;
/// Soft analytical rounded-rect shadow: encode `-(MODE_SHADOW_BASE + spread_px)`.
pub(crate) const MODE_SHADOW_BASE: f32 = 4.0;

const VS_BODY: &str = r"
uniform mat4 mvp;
void main() {
    fragTexCoord = vertexTexCoord;
    fragColor = vertexColor;
    fragParams = vertexNormal;
    fragMode = vertexPosition.z;
    gl_Position = mvp * vec4(vertexPosition.xy, -0.5, 1.0);
}
";

const FS_BODY: &str = r"
uniform sampler2D texture0;
uniform vec4 colDiffuse;

float sdRoundBox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    if (fragMode > -3.5 && fragMode <= 0.25) {
        OUT = TEX(texture0, fragTexCoord) * colDiffuse * fragColor;
        return;
    }

    float cov;
    if (fragMode >= 4.0) {
        float stroke = fragMode - 4.0;
        float d = sdRoundBox(fragTexCoord, fragParams.xy, fragParams.z);
        cov = clamp(0.5 - d, 0.0, 1.0) - clamp(0.5 - (d + stroke), 0.0, 1.0);
    } else if (fragMode <= -4.0) {
        float spread = -fragMode - 4.0;
        float d = sdRoundBox(fragTexCoord, fragParams.xy, fragParams.z);
        float t = clamp((d + spread * 0.18) / (spread * 1.18), 0.0, 1.0);
        float u = 1.0 - t;
        cov = u * u;
    } else if (fragMode < 1.75) {
        float r = fragParams.z;
        if (fragMode >= 0.75) {
            bool topOnly = fragMode < 1.25;
            r = ((topOnly && fragTexCoord.y < 0.0) || (!topOnly && fragTexCoord.y > 0.0)) ? r : 0.0;
        }
        float d = sdRoundBox(fragTexCoord, fragParams.xy, r);
        cov = clamp(0.5 - d, 0.0, 1.0);
    } else if (fragMode < 2.25) {
        float d = min(fragParams.x, min(fragParams.y, fragParams.z));
        cov = clamp(d + 0.5, 0.0, 1.0);
    } else if (fragMode < 2.75) {
        bool roundCap = fragParams.x < 0.0;
        float rMid = abs(fragParams.x);
        float halfT = fragParams.y;
        float scy = fragParams.z;
        float scx = sqrt(max(0.0, 1.0 - scy * scy));
        vec2 p = vec2(abs(fragTexCoord.x), fragTexCoord.y);
        float rIn = max(0.0, rMid - halfT);
        float rOut = rMid + halfT;
        float lenP = length(p);
        float dOuter = lenP - rOut;
        float dRad = (rIn > 0.001) ? max(dOuter, rIn - lenP) : dOuter;
        float d;
        if (scy * p.x > scx * p.y) {
            if (roundCap) {
                d = length(p - vec2(scx, scy) * rMid) - halfT;
            } else {
                float proj = clamp(dot(p, vec2(scx, scy)), rIn, rOut);
                d = length(p - vec2(scx, scy) * proj);
            }
        } else if (roundCap) {
            d = dRad;
        } else {
            float dAng = dot(p, vec2(scy, -scx));
            d = max(dRad, dAng);
        }
        cov = clamp(0.5 - d, 0.0, 1.0);
    } else {
        float sd = (0.5 - TEX(texture0, fragTexCoord).a) * fragParams.y;
        cov = clamp(0.5 - sd * fragParams.x, 0.0, 1.0);
    }

    if (cov <= 0.0) discard;
    OUT = vec4(fragColor.rgb * colDiffuse.rgb, fragColor.a * colDiffuse.a * cov);
}
";

fn sources(version: i32) -> Option<(String, String)> {
    use ffi::rlGlVersion as V;
    const ES_FS_PREC: &str =
        "#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;\n#else\nprecision mediump float;\n#endif\n";
    const VS_NEW: &str = "\
in vec3 vertexPosition;\n\
in vec2 vertexTexCoord;\n\
in vec3 vertexNormal;\n\
in vec4 vertexColor;\n\
out vec2 fragTexCoord;\n\
out vec4 fragColor;\n\
out vec3 fragParams;\n\
out float fragMode;\n";
    const VS_OLD: &str = "\
attribute vec3 vertexPosition;\n\
attribute vec2 vertexTexCoord;\n\
attribute vec3 vertexNormal;\n\
attribute vec4 vertexColor;\n\
varying vec2 fragTexCoord;\n\
varying vec4 fragColor;\n\
varying vec3 fragParams;\n\
varying float fragMode;\n";
    const FS_NEW: &str = "\
in vec2 fragTexCoord;\n\
in vec4 fragColor;\n\
in vec3 fragParams;\n\
in float fragMode;\n\
out vec4 finalColor;\n\
#define TEX texture\n\
#define OUT finalColor\n";
    const FS_OLD: &str = "\
varying vec2 fragTexCoord;\n\
varying vec4 fragColor;\n\
varying vec3 fragParams;\n\
varying float fragMode;\n\
#define TEX texture2D\n\
#define OUT gl_FragColor\n";

    let (vs_head, fs_head) = match version {
        v if v == V::RL_OPENGL_33 as i32 || v == V::RL_OPENGL_43 as i32 => {
            (format!("#version 330\n{VS_NEW}"), format!("#version 330\n{FS_NEW}"))
        }
        v if v == V::RL_OPENGL_ES_30 as i32 => (
            format!("#version 300 es\nprecision highp float;\n{VS_NEW}"),
            format!("#version 300 es\n{ES_FS_PREC}{FS_NEW}"),
        ),
        v if v == V::RL_OPENGL_ES_20 as i32 => {
            (format!("#version 100\nprecision highp float;\n{VS_OLD}"), format!("#version 100\n{ES_FS_PREC}{FS_OLD}"))
        }
        v if v == V::RL_OPENGL_21 as i32 => (format!("#version 120\n{VS_OLD}"), format!("#version 120\n{FS_OLD}")),
        _ => return None,
    };
    Some((vs_head + VS_BODY, fs_head + FS_BODY))
}

pub(crate) struct UiShader {
    pub(crate) shader: ffi::Shader,
}

impl UiShader {
    pub(crate) fn load() -> Self {
        let empty = Self { shader: ffi::Shader { id: 0, locs: std::ptr::null_mut() } };
        if !unsafe { ffi::IsWindowReady() } {
            return empty;
        }
        let ver = unsafe { ffi::rlGetVersion() };
        let Some((vs, fs)) = sources(ver) else { return empty };
        let (Ok(vs_c), Ok(fs_c)) = (CString::new(vs), CString::new(fs)) else { return empty };
        let shader = unsafe { ffi::LoadShaderFromMemory(vs_c.as_ptr(), fs_c.as_ptr()) };
        if shader.id == 0 || shader.id == unsafe { ffi::rlGetShaderIdDefault() } {
            return empty;
        }
        Self { shader }
    }

    #[inline]
    pub(crate) fn ready(&self) -> bool {
        self.shader.id != 0
    }
}

impl Drop for UiShader {
    fn drop(&mut self) {
        if self.shader.id != 0
            && unsafe { ffi::IsWindowReady() }
            && self.shader.id != unsafe { ffi::rlGetShaderIdDefault() }
        {
            unsafe { ffi::UnloadShader(self.shader) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ffi::rlGlVersion as V;

    #[test]
    fn each_gl_version_gets_matching_sdf_shaders() {
        let cases = [
            (V::RL_OPENGL_33, "#version 330\n", "in vec3 vertexPosition;", "out vec4 finalColor;"),
            (V::RL_OPENGL_43, "#version 330\n", "in vec3 vertexPosition;", "out vec4 finalColor;"),
            (V::RL_OPENGL_ES_30, "#version 300 es\n", "precision highp float;", "GL_FRAGMENT_PRECISION_HIGH"),
            (V::RL_OPENGL_ES_20, "#version 100\n", "attribute vec3 vertexPosition;", "texture2D"),
            (V::RL_OPENGL_21, "#version 120\n", "attribute vec3 vertexPosition;", "gl_FragColor"),
        ];
        for (ver, header, vs_needle, fs_needle) in cases {
            let (vs, fs) = sources(ver as i32).expect("GL with shaders");
            assert!(vs.starts_with(header), "{ver:?} vs: {vs}");
            assert!(fs.starts_with(header), "{ver:?} fs: {fs}");
            assert!(vs.contains(vs_needle), "{ver:?} vs missing {vs_needle}");
            assert!(fs.contains(fs_needle), "{ver:?} fs missing {fs_needle}");
            assert!(vs.contains("gl_Position = mvp * vec4(vertexPosition.xy, -0.5, 1.0);"));
        }
        assert!(sources(V::RL_OPENGL_11 as i32).is_none());
    }

    #[test]
    fn mode_ranges_do_not_overlap_raylib_depth() {
        // Raylib 2D currentDepth stays in [-1.0, 0.0].
        for d in [-1.0f32, -0.5, 0.0] {
            assert!(d > -3.5 && d <= 0.25);
        }
        for m in [
            MODE_ROUND_BOX,
            MODE_ROUND_BOX_TOP,
            MODE_ROUND_BOX_BOTTOM,
            MODE_TRIANGLE,
            MODE_ARC,
            MODE_SDF_TEX,
            MODE_OUTLINE_BASE + 0.5,
            -(MODE_SHADOW_BASE + 0.5),
        ] {
            assert!(!(m > -3.5 && m <= 0.25), "mode {m} collides with passthrough range");
        }
    }
}
