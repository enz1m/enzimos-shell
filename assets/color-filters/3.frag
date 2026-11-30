#version 300 es
// SPDX-License-Identifier: MIT
precision highp float;
in vec2 v_texcoord;
layout(location = 0) out vec4 fragColor;
uniform sampler2D tex;

vec3 linearize(vec3 color) {
    return mix(pow((color + 0.055) / 1.055, vec3(2.4)), color / 12.92,
               lessThanEqual(color, vec3(0.04045)));
}

vec3 encode(vec3 color) {
    color = clamp(color, 0.0, 1.0);
    return mix(1.055 * pow(color, vec3(1.0 / 2.4)) - 0.055, color * 12.92,
               lessThanEqual(color, vec3(0.0031308)));
}

void main() {
    vec4 sampleColor = texture(tex, v_texcoord);
    vec3 source = linearize(sampleColor.rgb);
    // Machado et al. (2009), DOI 10.1109/TVCG.2009.113. Reassign the
    // difference in the affected channel to the other channels.
    vec3 simulated = vec3(
        dot(source, vec3( 0.367322,  0.860646, -0.227968)),
        dot(source, vec3( 0.280085,  0.672501,  0.047413)),
        dot(source, vec3(-0.011820,  0.042940,  0.968881)));
    vec3 lost = source - simulated;
    fragColor = vec4(encode(source + vec3(lost.g * 0.65, 0.0, lost.g * 0.85)), sampleColor.a);
}
