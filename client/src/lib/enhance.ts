import { fitSize } from "./fit.ts";

export type EnhanceLevel = "off" | "low" | "medium" | "high";
export const ENHANCE_LEVELS: EnhanceLevel[] = ["off", "low", "medium", "high"];

const PEAK: Record<EnhanceLevel, number> = { off: 0, low: -0.06, medium: -0.1, high: -0.14 };

export interface Area {
  w: number;
  h: number;
}

export function renderPlan(fw: number, fh: number, area: Area | null, level: EnhanceLevel): { w: number; h: number; enhance: boolean } {
  if (level === "off" || !(fw > 0 && fh > 0)) return { w: fw, h: fh, enhance: false };
  const size = area && area.w > 0 && area.h > 0 ? fitSize(fw, fh, area.w, area.h) : { w: fw, h: fh };
  if (size.w < fw || size.h < fh) return { w: fw, h: fh, enhance: false };
  return { w: size.w, h: size.h, enhance: true };
}

const VERTEX = `#version 300 es
void main() {
  // 盖住整个画面的一个三角形
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

const UPSCALE = `#version 300 es
precision highp float;
uniform sampler2D src;
uniform vec2 srcSize;
uniform vec2 ratio;
out vec4 color;
void main() {
  vec2 pos = gl_FragCoord.xy * ratio;
  vec2 t1 = floor(pos - 0.5) + 0.5;
  vec2 f = pos - t1;
  vec2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
  vec2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
  vec2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
  vec2 w3 = f * f * (-0.5 + 0.5 * f);
  vec2 w12 = w1 + w2;
  vec2 t0 = (t1 - 1.0) / srcSize;
  vec2 t3 = (t1 + 2.0) / srcSize;
  vec2 t12 = (t1 + w2 / w12) / srcSize;
  vec3 c =
      (texture(src, vec2(t0.x, t0.y)).rgb * w0.x + texture(src, vec2(t12.x, t0.y)).rgb * w12.x
        + texture(src, vec2(t3.x, t0.y)).rgb * w3.x) * w0.y
    + (texture(src, vec2(t0.x, t12.y)).rgb * w0.x + texture(src, vec2(t12.x, t12.y)).rgb * w12.x
        + texture(src, vec2(t3.x, t12.y)).rgb * w3.x) * w12.y
    + (texture(src, vec2(t0.x, t3.y)).rgb * w0.x + texture(src, vec2(t12.x, t3.y)).rgb * w12.x
        + texture(src, vec2(t3.x, t3.y)).rgb * w3.x) * w3.y;
  // 不超出最近 4 个像素的范围：不产生振铃
  ivec2 i = ivec2(floor(t1));
  ivec2 m = ivec2(srcSize) - 1;
  vec3 a = texelFetch(src, clamp(i, ivec2(0), m), 0).rgb;
  vec3 b = texelFetch(src, clamp(i + ivec2(1, 0), ivec2(0), m), 0).rgb;
  vec3 d = texelFetch(src, clamp(i + ivec2(0, 1), ivec2(0), m), 0).rgb;
  vec3 e = texelFetch(src, clamp(i + ivec2(1, 1), ivec2(0), m), 0).rgb;
  color = vec4(clamp(c, min(min(a, b), min(d, e)), max(max(a, b), max(d, e))), 1.0);
}`;

const SHARPEN = `#version 300 es
precision highp float;
uniform sampler2D img;
uniform float peak;
out vec4 color;
const vec3 Y = vec3(0.2126, 0.7152, 0.0722);
ivec2 m;
float luma(ivec2 p) { return dot(texelFetch(img, clamp(p, ivec2(0), m), 0).rgb, Y); }
void main() {
  ivec2 size = textureSize(img, 0);
  m = size - 1;
  ivec2 p = ivec2(int(gl_FragCoord.x), size.y - 1 - int(gl_FragCoord.y));
  vec3 rgb = texelFetch(img, p, 0).rgb;
  float e = dot(rgb, Y);
  float a = luma(p + ivec2(-1, -1)), b = luma(p + ivec2(0, -1)), c = luma(p + ivec2(1, -1));
  float d = luma(p + ivec2(-1, 0)), f = luma(p + ivec2(1, 0));
  float g = luma(p + ivec2(-1, 1)), h = luma(p + ivec2(0, 1)), i = luma(p + ivec2(1, 1));
  // 十字和 3×3 的最小、最大值加在一起（0 ~ 2）：离 0 或 2 越近，反差已经越大，越少锐化
  float mn = min(min(min(d, e), min(f, b)), h);
  mn += min(mn, min(min(a, c), min(g, i)));
  float mx = max(max(max(d, e), max(f, b)), h);
  mx += max(mx, max(max(a, c), max(g, i)));
  float amp = sqrt(clamp(min(mn, 2.0 - mx) / max(mx, 1e-5), 0.0, 1.0));
  float w = amp * peak;
  float l = (e + w * (b + d + f + h)) / (1.0 + 4.0 * w);
  color = vec4(clamp(rgb + (l - e), 0.0, 1.0), 1.0);
}`;

const MAX_FAILURES = 3;

class Enhancer {
  private readonly canvas: OffscreenCanvas;
  private readonly gl: WebGL2RenderingContext;
  private readonly upscale: WebGLProgram;
  private readonly sharpen: WebGLProgram;
  private readonly src: WebGLTexture;
  private readonly mid: WebGLTexture;
  private readonly fbo: WebGLFramebuffer;
  private readonly vao: WebGLVertexArrayObject | null;
  private readonly maxSize: number;
  private midW = 0;
  private midH = 0;
  private u: {
    src: WebGLUniformLocation | null;
    srcSize: WebGLUniformLocation | null;
    ratio: WebGLUniformLocation | null;
    img: WebGLUniformLocation | null;
    peak: WebGLUniformLocation | null;
  };

  constructor() {
    this.canvas = new OffscreenCanvas(16, 16);
    const gl = this.canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: false,
      preserveDrawingBuffer: false,
    });
    if (!gl) throw new Error("no WebGL2");
    this.gl = gl;
    this.upscale = program(gl, UPSCALE);
    this.sharpen = program(gl, SHARPEN);
    this.u = {
      src: gl.getUniformLocation(this.upscale, "src"),
      srcSize: gl.getUniformLocation(this.upscale, "srcSize"),
      ratio: gl.getUniformLocation(this.upscale, "ratio"),
      img: gl.getUniformLocation(this.sharpen, "img"),
      peak: gl.getUniformLocation(this.sharpen, "peak"),
    };
    this.src = texture(gl, gl.LINEAR);
    this.mid = texture(gl, gl.NEAREST);
    this.fbo = gl.createFramebuffer()!;
    this.maxSize = Math.min(gl.getParameter(gl.MAX_TEXTURE_SIZE) as number, gl.getParameter(gl.MAX_RENDERBUFFER_SIZE) as number);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    this.vao = gl.createVertexArray();
    if (this.vao) gl.bindVertexArray(this.vao);
  }

  get lost(): boolean {
    return this.gl.isContextLost();
  }

  dispose() {
    const gl = this.gl;
    if (!gl.isContextLost()) {
      gl.deleteProgram(this.upscale);
      gl.deleteProgram(this.sharpen);
      gl.deleteTexture(this.src);
      gl.deleteTexture(this.mid);
      gl.deleteFramebuffer(this.fbo);
      if (this.vao) gl.deleteVertexArray(this.vao);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    }
    this.canvas.width = 1;
    this.canvas.height = 1;
  }

  render(frame: VideoFrame, w: number, h: number, level: EnhanceLevel): OffscreenCanvas | null {
    const gl = this.gl;
    const fw = frame.displayWidth;
    const fh = frame.displayHeight;
    if (w > this.maxSize || h > this.maxSize || fw > this.maxSize || fh > this.maxSize) return null;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.src);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, frame);

    let img = this.src;
    if (w !== fw || h !== fh) {
      if (this.midW !== w || this.midH !== h) {
        gl.bindTexture(gl.TEXTURE_2D, this.mid);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
        gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.mid, 0);
        this.midW = w;
        this.midH = h;
        gl.bindTexture(gl.TEXTURE_2D, this.src);
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
      gl.viewport(0, 0, w, h);
      gl.useProgram(this.upscale);
      gl.uniform1i(this.u.src, 0);
      gl.uniform2f(this.u.srcSize, fw, fh);
      gl.uniform2f(this.u.ratio, fw / w, fh / h);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      img = this.mid;
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.bindTexture(gl.TEXTURE_2D, img);
    gl.useProgram(this.sharpen);
    gl.uniform1i(this.u.img, 0);
    gl.uniform1f(this.u.peak, PEAK[level]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (gl.isContextLost()) throw new Error("WebGL context lost");
    return this.canvas;
  }
}

function program(gl: WebGL2RenderingContext, fragment: string): WebGLProgram {
  const p = gl.createProgram()!;
  const shaders: WebGLShader[] = [];
  try {
    for (const [type, src] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, fragment]] as const) {
      const s = gl.createShader(type)!;
      shaders.push(s);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS) && !gl.isContextLost()) {
        throw new Error(`shader: ${gl.getShaderInfoLog(s)}`);
      }
      gl.attachShader(p, s);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS) && !gl.isContextLost()) {
      throw new Error(`program: ${gl.getProgramInfoLog(p)}`);
    }
    return p;
  } catch (e) {
    gl.deleteProgram(p);
    throw e;
  } finally {
    for (const s of shaders) {
      gl.detachShader(p, s);
      gl.deleteShader(s);
    }
  }
}

function texture(gl: WebGL2RenderingContext, filter: number): WebGLTexture {
  const t = gl.createTexture()!;
  gl.bindTexture(gl.TEXTURE_2D, t);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  return t;
}

export class StreamEnhancer {
  private enhancer: Enhancer | null = null;
  private failures = 0;

  render(frame: VideoFrame, w: number, h: number, level: EnhanceLevel): OffscreenCanvas | null {
    if (this.failures >= MAX_FAILURES || typeof OffscreenCanvas === "undefined") return null;
    try {
      if (!this.enhancer || this.enhancer.lost) {
        this.enhancer?.dispose();
        this.enhancer = new Enhancer();
      }
      const out = this.enhancer.render(frame, w, h, level);
      this.failures = 0;
      return out;
    } catch (e) {
      this.enhancer?.dispose();
      this.enhancer = null;
      if (++this.failures >= MAX_FAILURES) console.warn("picture enhancement unavailable, using the browser's scaling", e);
      return null;
    }
  }

  dispose() {
    this.enhancer?.dispose();
    this.enhancer = null;
  }
}

const shared = new StreamEnhancer();

export function enhance(frame: VideoFrame, w: number, h: number, level: EnhanceLevel): OffscreenCanvas | null {
  return shared.render(frame, w, h, level);
}
