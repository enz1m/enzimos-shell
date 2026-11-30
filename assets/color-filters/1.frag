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
    float luminance = dot(linearize(sampleColor.rgb), vec3(0.2126, 0.7152, 0.0722));
    fragColor = vec4(encode(vec3(luminance)), sampleColor.a);
}
