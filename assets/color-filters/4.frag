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
        dot(source, vec3( 1.255528, -0.076749, -0.178779)),
        dot(source, vec3(-0.078411,  0.930809,  0.147602)),
        dot(source, vec3( 0.004733,  0.691367,  0.303900)));
    vec3 lost = source - simulated;
    fragColor = vec4(encode(source + vec3(lost.b * 0.65, lost.b * 0.85, 0.0)), sampleColor.a);
}
