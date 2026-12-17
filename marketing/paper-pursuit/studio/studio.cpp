#include <cmath>
#include <vector>
#include <algorithm>
#include <cstdint>
#include <cstdio>
using namespace std;
constexpr float pi = 3.14159265359f;
struct V {
    float x = 0, y = 0, z = 0;
    V operator+(V b) const { return {x + b.x, y + b.y, z + b.z}; }
    V operator-(V b) const { return {x - b.x, y - b.y, z - b.z}; }
    V operator*(float f) const { return {x * f, y * f, z * f}; }
    V operator*(V b) const { return {x * b.x, y * b.y, z * b.z}; }
    float dot(V b) const { return x * b.x + y * b.y + z * b.z; }
    V cross(V b) const { return {y * b.z - z * b.y, z * b.x - x * b.z, x * b.y - y * b.x}; }
    float length() const { return sqrtf(dot(*this)); }
    V unit() const { return *this * (1 / max(.00001f, length())); }
};
V X = {1, 0, 0}, Y = {0, 1, 0}, Z = {0, 0, 1}, white = {1, 1, 1};
struct T {
    V p = {}, x = X, y = Y, z = Z;
    V d(V a) const { return x * a.x + y * a.y + z * a.z; }
    V operator()(V a) const { return p + d(a); }
    T operator*(T b) const { return {(*this)(b.p), d(b.x), d(b.y), d(b.z)}; }
};
T shift(float x, float y, float z) { return {{x, y, z}}; }
T rot(float a) { return {{}, {cosf(a), sinf(a), 0}, {-sinf(a), cosf(a), 0}, Z}; }
T yaw(float a) { return {{}, {cosf(a), 0, -sinf(a)}, Y, {sinf(a), 0, cosf(a)}}; }
T tip(float a) { return {{}, X, {0, cosf(a), sinf(a)}, {0, -sinf(a), cosf(a)}}; }
float sat(float a) { return min(1.f, max(0.f, a)); }
float ease(float a, float l, float h) {
    float b = sat((a - l) / (h - l));
    return b * b * (3 - 2 * b);
}
float sq(float x) { return x * x; }
int W, H;
float lens, focus, aperture, tm;
V eye, direction, rightv, upv;
struct P {
    float x, y, z;
    V col;
    float u, v;
};
struct Pixel {
    uint8_t b, g, r, a;
};
vector<float> depth;
vector<V> col, tmp;
Pixel *atlas, *screen;
int sw, sh;
V project(V p) {
    V a = p - eye;
    float d = a.dot(direction);
    return {W * .5f + lens * a.dot(rightv) / d, H * .5f - lens * a.dot(upv) / d, d};
}
void camera(V aim, float phi, float elev, float dist, float width, float blur) {
    eye = aim + V{sinf(phi) * cosf(elev), sinf(elev), cosf(phi) * cosf(elev)} * dist;
    direction = (aim - eye).unit();
    rightv = direction.cross(Y).unit();
    upv = rightv.cross(direction);
    lens = W * dist / width;
    focus = dist;
    aperture = blur * W;
}
enum M { SOOT, EMBER, STEEL, GOLD, RUBBER, BONE, LED, SCREEN, BLACK, ORANGE, PLATE, TITAN };
bool sun = false;
V bg(float x, float y) {
    if (sun)
        return V{.99, .918, .813} * (.96f + .052f * x + .03f * y);
    return V{.053, .063, .077} + V{.155, .18, .23} * sat(.90f - 1.65f * sq(y - .54f) - sq(x * .8f - .12f));
}
void begin() {
    col.resize(W * H);
    tmp.resize(W * H);
    depth.assign(W * H, 500);
    for (int y = 0; y < H; y++)
        for (int x = 0; x < W; x++)
            col[y * W + x] = bg(float(x) / W, float(y) / H);
}
V illuminate(V pos, V n, int m) {
    V v = (eye - pos).unit();
    float nv = sat(n.dot(v));
    V r = n * (2 * nv) - v;
    float rim = sq(1 - nv), grazing = sq(rim);
    V a = V{-.52, .79, .33}, b = V{.62, .57, -.54};
    float key = sat(.25f + .75f * n.dot(a)), fill = sat(.22f + .78f * n.dot(b));
    float light = .31f + .63f * key + .21f * fill + .06f * n.y;
    float sm = m == STEEL || m == GOLD ? .075 : m == TITAN ? .16 : m == SCREEN ? .05 : .42;
    auto strip = [&](float center, float width, float value) {
        return ease(abs(value - center), width + sm, width - sm * .46f);
    };
    float softbox = strip(-.58, .22, r.x) * ease(r.y, -.36, .2) * ease(r.z, -.5, .1);
    float rimbox = strip(.34, .16, r.y) * ease(r.z, .05, -.34);
    float vertical = strip(.84, .079, r.x) * ease(r.y, -.65, -.12);
    float sky = strip(.88, .09, r.y);
    V env = V{1, .96, .88} * (softbox + .61f * sky) + V{.72, .87, 1.06} * (rimbox * 1.6f + vertical * .86f);
    env = env + V{1, .49, .20} * (strip(-.34, .13, r.y) * ease(r.x, -.15, -.8) * .72f);
    float bot = ease(r.y, .02, -.76);
    if (sun)
        env = env + V{1, .36, .08} * (.76f * bot);
    if (m == STEEL || m == GOLD || m == TITAN) {
        V s = V{.12, .135, .15} +
              V{.59, .65, .69} * (.5f + .5f * r.y) * (.42f + .36f * sinf(r.x * 10 + r.y * 3)) + env * .9f +
              white * (.31f * grazing + .115f * bot);
        if (m == GOLD)
            return s * V{1.25, .79, .34};
        if (m == TITAN)
            return s * V{.49, .52, .56};
        return s;
    }
    if (m == LED)
        return V{1.54, .89, .39};
    if (m == SCREEN)
        return env * (.04 + .55 * grazing) + white * (.065 * grazing);
    V base;
    switch (m) {
    case EMBER:
        base = {1.29, .32, .025};
        light = .305 + .668 * key + .082 * fill + .018 * n.y;
        break;
    case BONE:
        base = {.963, .903, .785};
        break;
    case BLACK:
        base = {.07, .083, .10};
        break;
    case RUBBER:
        base = {.144, .143, .148};
        break;
    case ORANGE:
        base = {1.01, .225, .036};
        break;
    case PLATE:
        base = {.21, .225, .244};
        break;
    default:
        base = {.222, .238, .263};
    }
    if (m == EMBER || m == ORANGE) {
        base.y += .097 * key;
        base.z += .036 * key;
    }
    if (m == BONE)
        return base * (light * .85f + .089f) + env * .044f + white * (.12f * grazing + .046f * rim);
    if (tm >= 100 && m == RUBBER)
        return base * (light * .61f) + env * .028f + white * .03f;
    V lit = base * light + env * ((m == RUBBER ? .068f : .138f) + .225f * rim) +
            white * (.14f * grazing + .03f * rim);
    if (m == EMBER)
        lit = lit - env * .082f;
    return lit + V{.99, .32, .06} * ((sun ? .26f : .035f) * max(0.f, -n.y));
}
P point(V p, V n, int mat, float u = 0, float v = 0) {
    V s = project(p);
    return {s.x, s.y, s.z, illuminate(p, n, mat), u, v};
}
void tri(P a, P b, P c, int tex = -1) {
    if (min({a.z, b.z, c.z}) < .05)
        return;
    int x1 = max(0, int(min({a.x, b.x, c.x}))), x2 = min(W - 1, int(max({a.x, b.x, c.x})));
    int y1 = max(0, int(min({a.y, b.y, c.y}))), y2 = min(H - 1, int(max({a.y, b.y, c.y})));
    if (x2 < x1 || y2 < y1)
        return;
    float dx = b.x - a.x, dy = b.y - a.y, ex = c.x - a.x, ey = c.y - a.y, den = dx * ey - dy * ex;
    if (abs(den) < .00001f)
        return;
    float d = 1 / den;
    dx *= d;
    dy *= d;
    ex *= d;
    ey *= d;
    for (int y = y1; y <= y2; y++) {
        float f = y + .5f - a.y;
        for (int x = x1; x <= x2; x++) {
            float g = x + .5f - a.x;
            float j = g * ey - f * ex, k = f * dx - g * dy, i = 1 - j - k;
            if (min({i, j, k}) < -.000015f)
                continue;
            int idx = y * W + x;
            float z = 1 / (i / a.z + j / b.z + k / c.z);
            if (z >= depth[idx])
                continue;
            V color = a.col * i + b.col * j + c.col * k;
            if (tex >= 0) {
                float u = (a.u * i / a.z + b.u * j / b.z + c.u * k / c.z) * z;
                float v = (a.v * i / a.z + b.v * j / b.z + c.v * k / c.z) * z;
                if (tex == 99) {
                    int m = clamp(int(u * sw), 0, sw - 1), n = clamp(int(v * sh), 0, sh - 1);
                    auto l = screen[n * sw + m];
                    color = color + V{float(l.r), float(l.g), float(l.b)} * (1 / 254.f);
                } else {
                    int m = clamp(int(u * 512), 0, 511), n = clamp(int(v * 512), 0, 511);
                    auto l = atlas[tex * 512 * 512 + n * 512 + m];
                    float opacity = l.a / 255.f;
                    color = color * (1 - opacity) +
                            V{float(l.r), float(l.g), float(l.b)} * ((.86f + .19f * color.x) / 255);
                }
            }
            col[idx] = color;
            depth[idx] = z;
        }
    }
}
void quad(P a, P b, P c, P d, int tex = -1) {
    tri(a, b, c, tex);
    tri(c, d, a, tex);
}
void box(T tr, float w, float h, float l, float r, float bevel, int material, int tex = -1, float taper = 0,
         int res = 7) {
    float hw = w * .5, hh = h * .5, hl = l * .5;
    r = min(r, min(hw, hl) - .00001f);
    float be = min({bevel, hh * .99f, r * .99f});
    vector<P> prev((res + 1) * 4), cur(prev.size());
    int rings = res >= 6 ? 5 : 2;
    for (int i = 0; i <= 2 * rings + 1; i++) {
        bool top = i > rings;
        float theta = (top ? (i - rings - 1.f) : i - rings) * pi * .5 / rings;
        float y = (top ? 1 : -1) * (hh - be) + be * sinf(theta);
        float shrink = taper * (.5f + y / h);
        float rad = r - be + be * cosf(theta);
        float dx = hw - r - shrink, dz = hl - r - shrink;
        for (int j = 0; j < (int)cur.size(); j++) {
            int side = j / (res + 1);
            float a = (side + (j % (res + 1)) / float(res)) * pi * .5f;
            float s = sinf(a), c = cosf(a);
            V n = tr.d({s * cosf(theta), sinf(theta) + taper / h * cosf(theta), c * cosf(theta)}).unit();
            float x = (side < 2 ? dx : -dx) + s * rad, z = (side == 0 || side == 3 ? dz : -dz) + c * rad;
            cur[j] =
                point(tr({x, y, z}), n, material, .5f + .5f * x / (hw - taper), .5f + .5f * z / (hl - taper));
        }
        int count = cur.size();
        if (i > 0)
            for (int j = 0; j < count; j++) {
                int k = (j + 1) % count;
                quad(prev[j], prev[k], cur[k], cur[j]);
            }
        if (!i || i == 2 * rings + 1) {
            auto p = point(tr({0, y, 0}), tr.y * (top ? 1 : -1), material, .5, .5);
            for (int j = 0; j < count; j++)
                tri(p, cur[j], cur[(j + 1) % count], top ? tex : -1);
        }
        cur.swap(prev);
    }
}
void cylinder(V a, V b, float rad, int m, int seg = 20) {
    V d = (b - a).unit(), x = d.cross(abs(d.y) < .95 ? Y : X).unit(), y = x.cross(d);
    P p = point(a, d * -1, m), q = point(b, d, m), last1, last2;
    for (int i = 0; i <= seg; i++) {
        float phase = i * 2 * pi / seg;
        V n = x * cosf(phase) + y * sinf(phase);
        P u = point(a + n * rad, n, m), v = point(b + n * rad, n, m);
        if (i) {
            quad(last1, last2, v, u);
            P k = u, l = last1;
            k.col = l.col = p.col;
            tri(k, l, p);
            k = v;
            l = last2;
            k.col = l.col = q.col;
            tri(k, l, q);
        }
        last1 = u;
        last2 = v;
    }
}
void rod(T t, V a, V b, float radius, int material, int n = 20) { cylinder(t(a), t(b), radius, material, n); }
void block(T t, float w, float h, float l, float b, int mat) { box(t, w, h, l, b, b, mat, -1, 0, 4); }

void cap(T t, int color, int decal, int quality = 10) {
    box(t, 1.84, .82, 1.84, .205, .091, color, decal, .122, quality);
    if (color == EMBER) {
        box(t * shift(0, -.405, 0), 1.66, .115, 1.66, .18, .031, BLACK);
        box(t * shift(0, -.49, 0), 1.45, .15, 1.41, .193, .046, TITAN);
        box(t * shift(0, -.577, 0), 1.24, .05, 1.20, .135, .014, BLACK);
        T badge = t * shift(0, -.002, .864) * tip(1.426);
        box(badge, 1.04, .027, .185, .085, .011, BLACK);
        for (int i = 0; i < 11; i++)
            box(badge * shift(.086f * (i - 5), .015, 0) * yaw(-.31), .036, .009, .095, .015, .004,
                i < 8 ? LED : TITAN, -1, 0, 3);
        for (float f : {-1.f, 1.f}) {
            T s = t * shift(.862 * f, -.018, 0) * rot(-1.426 * f);
            for (int j = -2; j <= 2; j++)
                box(s * shift(0, 0, .143 * j), .245, .017, .05, .024, .007, ORANGE, -1, 0, 3);
        }
    }
}
#include "origami.h"
void floorScene(float y, float shadowX, float shadowY, float shadowZ, bool lines = false) {
    for (int j = 0; j < H; j++) {
        V slope = direction + upv * ((H * .5f - j - .5f) / lens);
        if (slope.y > -.002f)
            continue;
        float d = (y - eye.y) / slope.y;
        if (d <= 0 || d > 60)
            continue;
        V p = eye + slope * d - rightv * ((W * .5f - .5f) * d / lens);
        for (int i = 0; i < W; i++, p = p + rightv * (d / lens)) {
            float r = p.z - shadowZ;
            float x = p.x - shadowX;
            float shade = 1.f - .83f / (1 + sq(x * .76f + .16f) + sq(r * 1.07f) + sq(shadowY * .64f));
            float spot = 1 / (1 + .078f * sq(r + 1.f) + .044f * sq(x + 1));
            V c;
            if (sun)
                c = (V{.915, .837, .728} + V{.133, .124, .118} * spot) * shade;
            else
                c = (V{.058, .065, .078} + V{.235, .27, .32} * spot +
                     V{.30, .082, .013} * (spot / (1 + sq(x) * 1.93f + sq(r - 1.1f)))) *
                    shade;
            if (lines) {
                float dash = sat((cosf(p.x * 4.72f) + .28f) * 21.f);
                float fiber = .006f * sinf(418 * p.x + 71 * p.z) * cosf(363 * p.z - 51 * p.x);
                c = c + white * fiber;
                for (float side : {-1.f, 1.f}) {
                    auto a = plant(tm, side);
                    float u = p.x - a.x - .07f, v = r - .22f * side;
                    c = c * (1 - .69f / (1 + sq(u * 6.6f) + sq(v * 24) + sq(a.rise * .25f)));
                }
                c = c + white * (ease(abs(abs(r) - 1.32f), .031f, .011f) * .165f * dash);
            }
            int id = j * W + i;
            col[id] = c + (col[id] - c) * ease(d, focus + 3, focus + 13);
            depth[id] = d;
        }
    }
}
void device(T a, float w, float l, bool phone) {
    T t = a * tip(pi / 2);
    float rad = phone ? .264 : .108;
    float h = phone ? .216 : .125;
    box(t, w + .16, h, l + .16, rad + .072, .044, STEEL, -1, 0, 14);
    box(t * shift(0, .008, 0), w + .168, h - .055, l + .168, rad + .074, .018, TITAN, -1, 0, 14);
    box(t * shift(0, h * .5, 0), w + .129, .062, l + .129, rad + .06, .03, BLACK, -1, 0, 14);
    box(t * shift(0, h * .5 + .032, 0), w, .006, l, rad, .002, SCREEN, 99, 0, 17);
    if (phone) {
        for (int i = 0; i < 3; i++)
            block(
                t * shift(i == 2 ? w * .5 + .09 : -w * .5 - .09, 0, i == 0 ? -1.43 : (i == 1 ? -.92 : -.71)),
                .042, .085, i == 2 ? .61 : .394, .02, STEEL);
        for (float s : {-1.f, 1.f})
            for (float d : {-1.f, 1.f})
                block(t * shift(s * (w * .5 + .085), 0, d * 2.04), .006, .163, .037, .002, BLACK);
    }
}
void screenScene(float b) {
    bool phone = b >= 36;
    float easein = ease(b, 12, 13.82);
    float zoom = ease(b, 14.72, 17.5);
    float art = ease(b, 19.85, 20.78);
    float chat = ease(b, 23.5, 25.36);
    float tests = ease(b, 27.54, 29);
    if (!phone) {
        float x = -.66f * (1 - easein) + 1.47f * zoom + .01f * art - 2.93f * chat + 2.91f * tests;
        float y = 1.24f + .255f * zoom - 1.51f * art + 1.61f * chat + .13f * tests;
        float angle = -.265f * (1 - easein) + .13f * zoom - .205f * art + .14f * chat - .151f * tests;
        float d = 6.73f - 2.71f * zoom - .46f * art + .01f * chat - .06f * tests;
        camera({x, y, 0}, angle, .106f * (1 - easein) - .055f * zoom + .08f * art, 12, d, .018);
        begin();
        device(shift(0, -1.67f * sq(1 - easein), 0) * rot(.035f * (1 - easein)), 6, 4.70, false);
    } else {
        float u = ease(b, 36, 38.15), d = ease(b, 39.16, 40.7);
        float type = ease(b, 41.42, 42.84), reply = ease(b, 44.82, 46.31);
        float git = ease(b, 47.12, 48.66), commit = ease(b, 51.2, 52.34), done = ease(b, 55.4, 56.87);
        float ang = 1.074f * (1 - u) - .118f + .16f * type - .16f * git + .22f * done;
        float w = 5.94f - 1.92f * u - .5f * d - .11f * type + .13f * reply - .064f * git + .18f * commit -
                  .05f * done;
        float y = .78f + 1.34f * u - 1.1f * d - 1.73f * type + .92f * reply + 1.88f * git - .165f * commit -
                  .018f * done;
        camera({0.f + .01f * type - .015f * git + .115f * commit, y, 0}, ang, .26f * (1 - u) + .048f, 10, w,
               .015);
        begin();
        device(shift(0, -1.9f * (1 - u), 0) *
                   rot(-.29f * (1 - u) + .039f - .064f * type + .052f * git - .036f * commit),
               3, 6, true);
    }
}
void settle(T t, float p) {
    if (p <= 0)
        return;
    tmp = col;
    cap(t, BONE, 0);
    for (int i = 0; i < W * H; i++)
        col[i] = tmp[i] * (1 - p) + col[i] * p;
}
float smooth(float x, float l, float r) {
    float a = sat((x - l) / (r - l));
    return a * a * a * (10 + a * (-15 + 6 * a));
}
T hinge(float x, float y, float open, float angle, float scale) {
    float thick = .004f + .996f * ease(open, .06, 1);
    float z = scale * (.7382f) * sinf(angle);
    float support = scale * .231f * thick * sinf(angle);
    T pose = shift(x, y + support, z) * tip(-angle) * size3(scale);
    pose.z = pose.z * thick;
    return pose;
}
void key(float b) {
    float q = ease(b, 0, 3.7), push = ease(b, 1.76, 2.25) - ease(b, 2.33, 3.11);
    float rise = ease(b, 2.54, 4.59), expand = ease(b, 2.79, 4.88), bloom = ease(b, 3.01, 4.86);
    float step = ease(b, 5.08, 6.84), jump = sat((b - 7.f) / 1.13f);
    float top = .435f - .206f * push;
    float sc = .5424f + .4516f * expand;
    float reach = pi * .5f * (1 - rise);
    float y = top + .001f + sc * (.038f * sinf(pi * rise)) + .155f * sq(sinf(pi * bloom)) +
              jump * (1.73f - 1.21f * jump);
    float tx = .239f * step + .183f * ease(b, 6.31, 7.13) + 1.582f * jump;
    camera({.164f * step + .25f * jump, .65f + .92f * rise + .12f * jump, 0},
           -.49f + .594f * q + .244f * rise, 1.25f - .48f * q - .53f * rise, 8.45f,
           2.35f + .79f * q + .45f * rise + .46f * jump, .127);
    focus -= .24f - .27f * rise;
    begin();
    floorScene(-.61, 0, 0, 0);
    for (int j = -6; j <= 3; j++)
        for (int i = -4; i <= 4; i++) {
            if (i == 0 && j == 0)
                continue;
            float d = sqrtf(i * i + j * j);
            float yy = -.11f - .14f * sq(sinf(pi * ease(b - d * .39f, 2.10, 3.35)));
            cap(shift(2 * i + (j < 0 ? -.41f : (j == 1 ? .64f : 0)), yy, 2 * j), SOOT,
                j == -2           ? 30 + i
                : j == -1         ? 5 + i
                : j == 0          ? 15 + i
                : j == 1 && i < 3 ? 24 + i
                                  : -1,
                4);
        }
    T key = shift(0, top - .41, 0);
    if (b <= 2.19f) {
        cap(key, BONE, 0);
        return;
    }
    cap(key, BONE, -1);
    auto keyboardDepth = depth;
    unfolding = ease(b, 2.53, 4.59);
    T body = hinge(tx, y, rise, reach, sc);
    float excitement = .58f * ease(b, 3.2, 4.71) - .58f * ease(b, 4.87, 5.54) +
                       .75f * (ease(b, 5.48, 5.89) - ease(b, 5.99, 6.51));
    rex(body, (b - 6.34f) * .5, ease(b, 6.63, 7.64), rise, excitement,
        .07f * sinf(9 * b) * sinf(rise * pi) - .09f * ease(b, 6.37, 6.8) + .174f * ease(b, 6.8, 7.35));
    finishPaper({0, top + .66f, 0}, 4.3f, .49f);
    if (b < 2.65f) {
        depth.swap(keyboardDepth);
        for (float &v : depth)
            v += .0005f;
        settle(key, 1 - smooth(b, 2.19, 2.65));
    }
}
void stride(float b) {
    float u = ease(b, 8, 12);
    float x = (b - landing) * pace;
    camera({.87f * x + .177f, 1.06, 0}, .41f - .56f * u, .171f + .048f * u, 8.3f, 3.51f + .15f * u, .043f);
    begin();
    floorScene(0, x, .83, 0, true);
    rex(shift(x, .116f * sat((landing - b) * 6), 0), (b - landing) * .5f, 1, 1, .45f * sq(sinf(pi * u)));
    finishPaper({x, .57, 0}, 4.26f, .55);
}
V papers[5] = {
    {1.17, .343, .054}, {.31, .75, .716}, {.42, .60, 1.015}, {1.16, .661, .093}, {.755, .505, 1.042}};
void parade(float b) {
    float u = ease(b, 32, 36);
    camera({0, 1.31f + u * .7f, 0}, .63f - .25f * u, .201f + .346f * u, 12 + 6 * u, 3.78f + 6.21f * u, .084);
    begin();
    floorScene(0, 0, 9, 0, false);
    for (int i = -2; i <= 1; i++)
        for (int j = -3; j <= 3; j++) {
            float z = i * 2.07f;
            float x = j * 3.83f + sin(i * 6.13f + 1.44f * j) * .36f + (i % 2) * 1.73f;
            if (i == 1 && j == 0)
                continue;
            float phase = b * .725f + .157f * i + .194f * j;
            ink = orange;
            if (i + j != 0)
                ink = ink * V{1.f, .90f + .42f * sq(sinf(x)), .9f};
            rex(shift(x, 0, z), phase, 1, 1, .35f);
        }
    finishPaper({0, 0, 0}, 16.f, .44);
}
void rollcall(float b) {
    camera({0, 0, 0}, 0, 0, 28, 9.2, .02);
    begin();
    for (int j = 0; j < 5; j++) {
        float u = b - 58 - j * .52f;
        if (u < 0)
            continue;
        float q = ease(u, 0, .96), v = ease(b, 65.12f + .04 * j, 66.12f + .04 * j);
        int alt[] = {0, 1, 2, 4, 3};
        ink = papers[alt[j]];
        float y = 2.08 - j * 1.71;
        rex(shift(-3.15 - 2.6 * (1 - q) + 8.4 * v, y + .107f * sinf(pi * q), 0) * size3(.755), u * .57, 1, 1,
            .35);
    }
    finishPaper({}, 14, 0);
}
void land(float b) {
    float flight = sat((b - 68.05f) / 1.98f);
    float zoom = ease(b, 68, 72.42);
    float tx = b < 68.05f ? -1.02f + .88f * (b - 68.05f) : -1.02f * sq(1 - flight);
    float rise = 1 - ease(b, 69.75, 71.41);
    float lift = 4.2f * flight * (1 - flight);
    float press = ease(b, 71.21, 71.52) - ease(b, 71.52, 71.98);
    float impact = ease(b, 70.02, 70.17) - ease(b, 70.17, 70.43);
    float h = -1.38f * (1 - ease(b, 68.21, 69.87)) - .068f * impact - .105f * press;
    float y = lift + .411f * flight + (flight == 1 ? h : 0.f);
    float follow = sq(sinf(pi * ease(b, 67.67, 70.72)));
    camera({-.19f * follow, .89f - .89f * zoom + .64f * follow, 1.22f * zoom}, .36f * (1 - zoom),
           .236f + 1.3347f * zoom, 10, 3.44f + 2.85f * zoom + .123f * ease(b, 72, 80) + .19f * follow, .05f);
    begin();
    floorScene(-.426 * ease(b, 68.37, 70.4), tx, 1.3f, 0);
    T key = shift(0, h, 0);
    if (b >= 71.77f) {
        cap(key, BONE, 0);
        return;
    }
    cap(key, BONE, -1);
    auto keyboardDepth = depth;
    float sc = 1 - .4576f * ease(b, 69.32, 71.35);
    unfolding = 1 - ease(b, 70.03, 71.39);
    T pose = hinge(tx, y, rise, pi * .5f * (1 - rise), sc);
    rex(pose, b * .5, 1 - ease(b, 67.89, 69.36), rise, .58f * sinf(pi * flight), -.071f * impact);
    finishPaper({tx, .87f, 0}, 4.62, .45);
    if (b > 71.25f) {
        depth.swap(keyboardDepth);
        for (float &v : depth)
            v += .0005f;
        settle(key, smooth(b, 71.34, 71.77));
    }
}
#include "stage.h"
void act(float b) {
    unfolding = 1;
    if (b >= 90) {
        sun = false;
        if (b < 100)
            closeup();
        else if (b >= 110)
            fridge(b - 110);
        else
            family(b - 100);
        return;
    }
    sun = b >= 32 && b < 36;
    ink = orange;
    if (b < 8)
        key(b);
    else if (b < 12)
        stride(b);
    else if (sun)
        parade(b);
    else if (b < 58)
        screenScene(b);
    else if (b < 66)
        rollcall(b);
    else
        land(b);
}

static inline uint8_t clip(float x) { return (uint8_t)max(0.f, min(255.f, x * 255 + .5f)); }
void process(Pixel *result) {
    for (int y = 0; y < H; y++)
        for (int x = 0; x < W; x++) {
            int i = W * y + x;
            float z = depth[i], s = 0;
            if (z < focus + 6) {
                for (int j = 0; j < 8; j++) {
                    int r = (j < 4 ? .013f : .039f) * W;
                    int a = (j & 1) ? 0 : r, b = (j & 1) ? r : 0;
                    if (j & 2) {
                        a = r * .707;
                        b = a * ((j & 1) ? 1 : -1);
                    }
                    if (y + abs(b) >= H || y < abs(b) || x + a >= W || x < a)
                        continue;
                    float h = depth[i + a + W * b], l = depth[i - a - W * b];
                    float u = z - h, v = z - l;
                    float c = .047f * (j < 4 ? 1 : 3);
                    s += sat(min(u + v, max(u, v)) / c) * sat(1 - min(abs(u), abs(v)) / (6 * c));
                }
            }
            col[i] = col[i] * (1 - .058f * s);
        }
    for (int pass = 0; pass < 3; pass++) {
        for (int y = 0; y < H; y++)
            for (int x = 0; x < W; x++) {
                int i = W * y + x;
                float blur = min(.026f * W, max(0.f, abs(1 - focus / depth[i]) - .054f) * aperture) * .48f;
                if (blur < .55f) {
                    tmp[i] = col[i];
                    continue;
                }
                V sum = col[i];
                float k = 1;
                for (int j = 1; j <= 6; j++) {
                    float r = j * blur / 6;
                    int a = roundf(pass ? r * .5f : r),
                        b = roundf(pass ? (pass == 1 ? .866f : -.866f) * r : 0);
                    int lo = max(0, min(H - 1, y - b)) * W + max(0, x - a),
                        hi = max(0, min(H - 1, y + b)) * W + min(W - 1, x + a);
                    if (depth[lo] >= depth[i] - .23f || depth[i] < focus) {
                        sum = sum + col[lo];
                        k++;
                    }
                    if (depth[hi] >= depth[i] - .23f || depth[i] < focus) {
                        sum = sum + col[hi];
                        k++;
                    }
                }
                tmp[i] = sum * (1 / k);
            }
        tmp.swap(col);
    }
    uint32_t rand = 83313;
    for (int i = 0; i < W * H; i++) {
        rand = rand * 1664525u + 1013904223u;
        V a = col[i] + white * ((int(rand >> 24) - 128) * .000109f);
        result[i] = {clip(a.z), clip(a.y), clip(a.x), 255};
    }
}
extern "C" void frame(Pixel *out, int width, int height, float b, Pixel *art, Pixel *display, int dw,
                      int dh) {
    W = width;
    H = height;
    atlas = art;
    screen = display;
    sw = dw;
    sh = dh;
    tm = b;
    act(b);
    process(out);
}
