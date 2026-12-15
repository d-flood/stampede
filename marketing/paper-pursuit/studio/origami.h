struct Paper {
    float grain, dx, dy, tint;
};
Paper stock[1024 * 1024];
V orange = {1.12, .325, .049}, scarlet = {.94, .192, .026}, cream = {1.15, 1.012, .751};
V ink = orange;
struct Facet {
    V a, b, c, color;
    int edges;
};
vector<Facet> facets;
T sheet;
float power = 1;
void face(V a, V b, V c, V col, int edges = 7) {
    facets.push_back({sheet(a), sheet(b), sheet(c), col * power, edges});
}
void panel(V a, V b, V c, V d, V color) {
    face(a, b, c, color, 3);
    face(c, d, a, color, 3);
}
T pivot(V anchor, T t) { return T{anchor} * t * T{anchor * -1}; }
T size3(float f) { return {{}, X * f, Y * f, Z * f}; }
struct Sunlight {
    static const int n = 1536;
    float map[n * n], scale;
    V root, ax, ay, az;
    V at(V p) const {
        V v = p - root;
        return {n * .5f + v.dot(ax) * scale, n * .5f + v.dot(ay) * scale, v.dot(az)};
    }
    void set(V center, float width) {
        root = center;
        scale = n / width;
        az = V{-.58f, 1, .48f}.unit();
        ax = Y.cross(az).unit();
        ay = az.cross(ax);
        fill_n(map, n * n, -1000.f);
        for (auto f : facets) {
            V a = at(f.a), b = at(f.b), c = at(f.c), ab = b - a, ac = c - a;
            int xl = max(0, int(min({a.x, b.x, c.x}))), xh = min(n - 1, int(max({a.x, b.x, c.x})));
            int yl = max(0, int(min({a.y, b.y, c.y}))), yh = min(n - 1, int(max({a.y, b.y, c.y})));
            float d = ab.x * ac.y - ab.y * ac.x;
            if (abs(d) < .001)
                continue;
            float r = 1 / d;
            for (int y = yl; y <= yh; y++)
                for (int x = xl; x <= xh; x++) {
                    float j = ((x - a.x) * ac.y - (y - a.y) * ac.x) * r,
                          k = ((y - a.y) * ab.x - (x - a.x) * ab.y) * r;
                    if (min({j, k, 1 - j - k}) >= -.0001f)
                        map[y * n + x] = max(map[y * n + x], a.z + j * ab.z + k * ac.z);
                }
        }
    }
    float occ(V p, float penumbra, float bias) const {
        V s = at(p);
        if (s.x < 26 || s.x > n - 27 || s.y < 26 || s.y > n - 27)
            return 0;
        static const float disk[16][2] = {{0, 0},        {.212, .352},  {-.245, -.131}, {.8, -.404},
                                          {.25, -.27},   {-.5, .32},    {-.74, .003},   {.923, .18},
                                          {.38, .812},   {.066, -.726}, {-.28, .95},    {-.71, .608},
                                          {-.39, -.777}, {.52, .079},   {.012, .61},    {-.585, -.502}};
        float z = map[int(s.y + .5f) * n + int(s.x + .5f)] - s.z;
        float radius = min(23.f, penumbra * scale * (.013f + .131f * max(.018f, z)));
        float sum = 0;
        for (auto &offset : disk) {
            int x = int(s.x + .5f + offset[0] * radius), y = int(s.y + .5f + offset[1] * radius);
            sum += sat((map[y * n + x] - s.z - bias) * 160);
        }
        return sum * .0625f;
    }
} light;
void shadeSurface(float base) {
    for (int j = 0; j < H; j++) {
        V d = direction + upv * ((H * .5f - j - .5f) / lens);
        for (int i = 0; i < W; i++) {
            int off = j * W + i;
            if (depth[off] >= focus + 5)
                continue;
            V pt = eye + (d + rightv * ((i + .5f - W * .5f) / lens)) * depth[off];
            float shade = light.occ(pt, 1.04, .005);
            col[off] = col[off] * (1 - shade * base);
        }
    }
}
void drawFacet(Facet f) {
    V a = project(f.a), b = project(f.b), c = project(f.c);
    if (min({a.z, b.z, c.z}) < .01f)
        return;
    V ab = b - a, ac = c - a;
    int xl = max(0, int(min({a.x, b.x, c.x}))), xh = min(W - 1, int(max({a.x, b.x, c.x})));
    int yl = max(0, int(min({a.y, b.y, c.y}))), yh = min(H - 1, int(max({a.y, b.y, c.y})));
    if (xl > xh || yl > yh)
        return;
    float d = ab.x * ac.y - ab.y * ac.x;
    if (abs(d) < .003)
        return;
    float r = 1 / d;
    V u = f.b - f.a, v = f.c - f.a, n = u.cross(v).unit(), look = (eye - f.a).unit();
    if (n.dot(look) < 0)
        n = n * -1;
    float nv = n.dot(look), nl = n.dot(light.az);
    V bu = u.unit(), bv = n.cross(bu);
    float rim = sat(n.dot(V{.64, .74, -.34}));
    float F = .671f + .15f * n.y + .30f * max(0.f, nl) + .106f * rim;
    float reflected = sat(n.dot(V{.22, -.58f, .71f}));
    float shine = powf(sat((light.az + look).unit().dot(n)), 18);
    float area = u.cross(v).length();
    float la = area / max(.001f, (v - u).length()), lb = area / max(.001f, v.length()),
          lc = area / max(.001f, u.length());
    float A = u.length() * 456, B = v.dot(bu) * 456, C = v.dot(bv) * 456;
    float soft = .0026f + min(.004f, .48f * a.z / lens);
    V gloss = white * (.038f * shine + .13f * sq(1 - nv)) + V{.117, .029, .001} * reflected;
    V base = f.color * F + gloss;
    for (int y = yl; y <= yh; y++)
        for (int x = xl; x <= xh; x++) {
            float j = ((x + .5f - a.x) * ac.y - (y + .5f - a.y) * ac.x) * r,
                  k = ((y + .5f - a.y) * ab.x - (x + .5f - a.x) * ab.y) * r, i = 1 - j - k;
            if (min({j, k, i}) < -.00001f)
                continue;
            int off = y * W + x;
            float z = 1 / (i / a.z + j / b.z + k / c.z);
            if (z >= depth[off])
                continue;
            j *= z / b.z;
            k *= z / c.z;
            i = 1 - j - k;
            V p = f.a + u * j + v * k;
            float tx = 2048 + j * A + k * B, ty = 2048 + k * C;
            int ix = int(tx) & 1023, iy = int(ty) & 1023;
            Paper q = stock[1024 * iy + ix],
                  coarse = stock[1024 * ((iy / 4 + 117) & 1023) + ((ix / 4 + 391) & 1023)];
            float rough = .037f * q.grain + .032f * (q.dx + q.dy) + .022f * coarse.grain;
            float margin =
                min({(f.edges & 2) ? i * la : 20, (f.edges & 4) ? j * lb : 20, (f.edges & 1) ? k * lc : 20});
            float edge = ease(margin + .0006f * q.grain, soft, .0003f);
            float crease = ease(margin, .026f, 0);
            float occl = light.occ(p, .74f, .005f + .009f * (1 - abs(nl)));
            V dye = base * (1 + rough - .102f * crease) +
                    white * (.021f * q.tint + .008f * q.grain + .01f * coarse.grain);
            dye = dye + (V{1.17, .944, .688} - dye) * (edge * .445f + .123f * q.tint);
            col[off] = dye * V{1 - .38f * occl, 1 - .53f * occl, 1 - .59f * occl};
            depth[off] = z;
        }
}
void finishPaper(V center, float w, float amount = .46f) {
    static bool ready = false;
    if (!ready) {
        FILE *fp = fopen("sheet.raw", "rb");
        if (!fp || fread(stock, sizeof(Paper), 1024 * 1024, fp) != 1024 * 1024)
            abort();
        fclose(fp);
        ready = true;
    }
    light.set(center, w);
    if (amount > 0)
        shadeSurface(amount);
    for (auto f : facets)
        drawFacet(f);
    facets.clear();
}

void disk(V p, float r, V color) {
    for (int i = 0; i < 32; i++) {
        float a = pi * i / 16, b = pi * (i + 1) / 16;
        face(p, p + V{cosf(a), sinf(a), 0} * r, p + V{cosf(b), sinf(b), 0} * r, color, 0);
    }
}
float unfolding = 1;
V unfold(V flat, V full) { return flat * (1 - unfolding) + full * unfolding; }
void foot(V hip, V joint, float side, float roll, float openness) {
    V v = joint - hip;
    float l = v.length(), s = side;
    V k = (hip + joint) * .5 + V{-v.y, v.x, 0}.unit() * sqrtf(max(6.f, sq(39.f) - sq(l * .5f))) +
          V{0, 0, s * 4};
    V accent = side < 0 ? V{-29, 28, k.z} : V{30, 31, k.z};
    k = k * openness + accent * (1 - openness);
    V thigh = (k - hip).unit(), calf = (joint - k).unit();
    V h = V{-thigh.y, thigh.x, 0} * 13.0f, c = V{-calf.y, calf.x, 0} * 6.f;
    V front = k + h * .62f, back = k - h * .39f, Y1 = hip - h * 1.09f + thigh * 2,
      Y2 = hip + h * 1.27f - thigh * 2;
    V spine = hip + V{0, 0, s * 7};
    V tendon = k + V{0, 0, s * 4.5f};
    V heel = joint - V{5, 3, 0}, toe = joint + V{5, -2, 0};
    V bottom = joint + V{0, 0, s * 3};
    if (unfolding < 1) {
        front = unfold(s > 0 ? V{41, 36, 21} : V{-18, 23, -21}, front);
        back = unfold(s > 0 ? V{26, 22, 21} : V{-35, 34, -21}, back);
        tendon = unfold(s > 0 ? V{36, 27, 23} : V{-28, 26, -23}, tendon);
        Y1 = unfold(s > 0 ? V{6, 64, 11} : V{-28, 60, -11}, Y1);
        Y2 = unfold(s > 0 ? V{56, 84, 11} : V{10, 51, -11}, Y2);
        spine = unfold(s > 0 ? V{21, 70, 12} : V{-8, 59, -12}, spine);
        heel = unfold(s > 0 ? V{69, 18, 17} : V{-55, 30, -17}, heel);
        toe = unfold(s > 0 ? V{79, 28, 17} : V{-47, 18, -17}, toe);
        bottom = unfold(s > 0 ? V{73, 23, 20} : V{-52, 21, -20}, bottom);
    }
    face(back, front, tendon, ink * .78f);
    face(heel, toe, bottom, ink * .85f);
    face(back, heel, tendon, ink * .72f);
    face(tendon, heel, bottom, ink * .88f);
    panel(front, tendon, bottom, toe, ink * .995f);
    face(Y1, back, spine, ink * .87f);
    face(spine, back, front, ink * 1.04f);
    face(spine, front, Y2, ink * .92f);
    face(Y1, spine, Y2, ink * .71f);
    T keep = sheet;
    sheet = sheet * pivot(joint, rot(roll));
    V e = joint + V{-10, -7, 6 * s}, f = joint + V{24, -7, 5 * s}, g = joint + V{18, 0, 5 * s},
      lobe = joint + V{-2, 6, 1 * s};
    V q = joint + V{8, -4, -7 * s};
    if (unfolding < 1) {
        e = unfold(s > 0 ? V{69, 18, 23} : V{-74, 0, -23}, e);
        f = unfold(s > 0 ? V{89, 1, 22} : V{-60, 0, -22}, f);
        g = unfold(s > 0 ? V{79, 28, 22} : V{-47, 18, -22}, g);
        lobe = unfold(s > 0 ? V{67, 29, 18} : V{-55, 30, -18}, lobe);
        q = unfold(s > 0 ? V{75, 20, 12} : V{-53, 22, -12}, q);
    }
    face(e, lobe, g, ink);
    face(e, g, f, ink * .88f);
    face(e, q, lobe, ink * .7f);
    face(g, q, lobe, ink * 1.1f);
    face(f, q, g, ink * .81f);
    face(f, e, q, ink * .72f);
    sheet = keep;
}
float pace = .645f, landing = 8.16666667f;
struct Plant {
    float x, rise, angle;
};
Plant plant(float time, float side) {
    float cycle = time - landing + (side < 0 ? 1 : 0);
    int count = int(floorf(cycle * .5f));
    float f = cycle - 2 * count;
    float swing = sat((f - 1.125f) / .875f);
    float arch = sq(sinf(pi * swing));
    float tilt = -.41f * arch * cosf(pi * swing) + .105f * arch;
    float x = pace * (.56f + 2 * count - (side < 0 ? 1 : 0) + 2 * ease(swing, 0, 1));
    float y = arch * (22 + 3 * cosf(pi * swing));
    if (time < landing) {
        x = side > 0 ? pace * .56f : pace * (-.44f);
        tilt = (side < 0 ? -.13f : .1f) * (1 - ease(time, 8, landing));
        y = (side < 0 ? 5.f : 0.f) * (1 - ease(time, 8, landing));
    }
    return {x, y, tilt};
}
void rex(T root, float phase, float walk, float open, float excite, float nod = 0) {
    T base = root * size3(.01);
    float omega = phase * 2 * pi;
    float bounce = walk * (3.5f - 4.15f * cosf(omega * 2 - .42f));
    float sway = walk * 2 * sinf(omega);
    if (tm >= 66 && tm < 72) {
        bounce -= 9 * sq(sinf(pi * ease(tm, 67.53, 68.13))) + 9 * sq(sinf(pi * ease(tm, 69.94, 70.42)));
    }
    if (tm >= 8 && tm < 12) {
        bounce = -.9f - 3.1f * cosf(omega * 2 - .72f) - 5 * sq(sinf(pi * ease(tm, 8.16, 8.68)));
        sway = 2.6f * sinf(omega + .11f);
    }
    if (tm >= 4.86 && tm < 8) {
        bounce = -5 * sinf(pi * ease(tm, 4.86, 5.36)) + 3 * sinf(pi * ease(tm, 5.42, 6.23)) -
                 10 * sinf(pi * ease(tm, 6.15, 6.99));
        sway = 3 * sinf(pi * ease(tm, 5.26, 6.3)) - 3 * sinf(pi * ease(tm, 6.34, 7.08));
    }
    T trunk = base * shift(0, bounce, sway) *
              pivot({-1, 78, 0}, rot(walk * .034f * sinf(omega * 2) + .047f * excite + nod) *
                                     yaw(.052f * walk * cosf(omega)));
    V crest = {-19, 110, 0}, neck = {40, 122, 0}, breast = {64, 84, 0}, belly = {-28, 60, 0},
      point = {-76, 81, 0};
    for (float side : {-1.f, 1.f}) {
        float f = phase + (side > 0 ? 0.f : .5f);
        f -= floorf(f);
        float u = sat((f - .55f) / .45f), arc = sinf(pi * u);
        float stride = f < .55f ? 47 - 172 * f : -47.6f + 94.6f * ease(u, 0, 1) - 10.5f * sinf(pi * 2 * u);
        float rise = arc * (25 + 8 * cosf(u * pi));
        float angle = arc * (.22f - .83f * cosf(u * pi));
        float x = (-1 + stride) * walk + (-8 + (57 - 32 * open) * side) * (1 - walk);
        V a = {x, 7 + rise * walk + 14 * (1 - open), 17 * side};
        float contactAngle = angle * walk;
        if (tm >= 8 && tm < 12) {
            auto stance = plant(tm, side);
            a.x = (stance.x - root.p.x) * 100;
            a.y = 7 + stance.rise;
            contactAngle = stance.angle;
        }
        if (tm >= 66 && tm < 70.06) {
            float cycle = tm - 66 + (side < 0 ? 1 : 0);
            float count = floorf(cycle * .5f);
            float progress = cycle - 2 * count;
            float swing = sat((progress - 1.08f) / .92f);
            float opening = sq(sinf(pi * swing));
            float tuck = ease(tm, 68.01, 68.87) - ease(tm, 69.14, 69.94);
            float slide = ease(tm, 68.01, 68.76);
            float stride = 88 * (.44f - progress + 2 * ease(swing, 0, 1));
            a.x = stride * (1 - slide) + (-8 + 25 * side) * slide;
            a.y = 7 + opening * (1 - slide) * 23 + (side < 0 ? 19 : 13) * tuck;
            contactAngle =
                -.31f * opening * (1 - slide) * cosf(pi * swing) + tuck * (side < 0 ? -.32f : .19f);
        }
        if (tm >= 4.86 && tm < 8) {
            float f = ease(tm, 5.30, 6.23), h = sq(sinf(pi * sat((tm - 5.30f) / .93f)));
            float go = side < 0 ? 7.0f : 6.51f;
            float u = ease(tm, go, 7.65);
            float anchor = side < 0 ? -.33f + .777f * f : .17f;
            a.x = ((anchor - root.p.x) / .00994f) * (1 - u) + (side < 0 ? -36 : 32) * u;
            a.y = 7 + (side < 0 ? h * 19 : 0) + u * (side < 0 ? 12 : 16);
            contactAngle = (side < 0 ? -.32f * h * cosf(f * pi) : 0) + u * (side < 0 ? -.41f : .16f);
        }
        V hip = {-3, 77 + bounce, side * 17 + sway};
        sheet = base;
        power = side > 0 ? .94f : .694f;
        foot(hip, a, side, contactAngle, open);
    }
    power = 1;
    V wing = {-13, 88, 22};
    for (float s : {-1.f, 1.f}) {
        sheet = trunk * T{{}, X, Y, Z * s};
        V ridge = wing, shoulder = {39, 96, 16}, sternum = {26, 77, 10}, seat = {-23, 70, 18},
          throat = {54, 104, 13};
        V q = {-96, 92, 4}, j = {-20, 101, 14};
        face(crest, neck, j, ink);
        face(j, neck, ridge, ink * 1.06f);
        face(seat, j, ridge, ink * .87f);
        face(seat, belly, ridge, ink * .76f);
        face(ridge, neck, belly, ink * 1.02f);
        face(neck, belly, sternum, cream);
        face(sternum, breast, neck, ink * .756f);
        face(neck, throat, breast, ink * 1.02f);
        face(throat, neck, {69, 131, 8}, ink * .83f);
        face(belly, breast, sternum, ink * .69f);

        T body = sheet;
        V tailRoot = {-23, 91, 0};
        sheet = body * pivot(tailRoot, rot(-.048f * sinf(omega - .86f) * walk - .186f * excite) *
                                           yaw(.099f * walk * sinf(omega - .9f) * s));
        V tip = {-132, 101, .56f};
        V seam = {-35, 86, 15};
        face(tip, crest, seam, ink * 1.13f);
        face(tip, seam, belly, ink * .90f);
        face(seam, crest, ridge, ink * .97f);
        face(seam, ridge, belly, ink * .95f);
        face(belly, tip, {-79, 82, 0}, ink * .755f);

        sheet = body * pivot({42, 105, 0}, rot(walk * .061f * cosf(omega * 2 - .77f) + .168f * excite));
        V top = {66, 153, 0}, snout = {111, 147, .65}, nose = {127, 131, 6}, chin = {95, 124, 9},
          eyelet = {76, 128, 17}, brow = {107, 143, 12}, baseNeck = {61, 88, 6};
        face(neck, top, eyelet, ink);
        face(neck, eyelet, baseNeck, ink * .961f);
        face(neck, baseNeck, breast, ink * .84f);
        face(eyelet, baseNeck, chin, ink);
        face(eyelet, top, brow, ink * 1.04f);
        face(brow, top, snout, ink * 1.22f);
        face(brow, snout, nose, ink * .88f);
        face(brow, eyelet, nose, ink * 1.09f);
        face(eyelet, nose, chin, ink * .97f);
        V inside = {94, 126, 0};
        face(nose, chin, inside, ink * .48f);
        face(nose, inside, {127, 131, 0}, ink * .61f);
        face(snout, nose, {127, 131, 0}, ink * .94f);
        T head = sheet;
        sheet = head * shift(89, 138, 15.07) * yaw(.172f) * ::tip(.13f);
        disk({}, 4.32, cream * 1.2f);
        sheet = head * pivot({80, 120, 4}, rot(.06f * walk * cosf(omega * 2) - .28f * excite));
        V hinge = {75, 122, 11}, lip = {118, 114, 4}, end = {113, 109, 6}, jaw = {80, 111, 13};
        face(hinge, lip, jaw, ink * .84f);
        face(lip, end, jaw, ink * 1.11f);
        face(hinge, jaw, baseNeck, ink * .96f);
        face(hinge, lip, {114, 115, 0}, ink * .46f);
        face(lip, end, {114, 115, 0}, ink * .66f);
        sheet = body * shift(s < 0 ? 14 * (1 - unfolding) : 0, s < 0 ? 18 * (1 - unfolding) : 0, 0) *
                pivot({50, 93, 12}, rot(-s * .209f * walk * cosf(omega + .42f) + .18f * excite));
        V upper = {45, 98, 17}, elbow = {62, 78, 21}, claw = {83, 73, 24}, pad = {79, 66, 22};
        face(upper, elbow, {50, 78, 22}, ink * .82f);
        face(upper, {59, 94, 18}, elbow, ink * 1.06f);
        face({50, 78, 22}, elbow, claw, ink * .84f);
        face(elbow, claw, {74, 83, 23}, ink * 1.07f);
        face(claw, {74, 83, 23}, {85, 78, 22}, cream);
        face(claw, {74, 76, 23}, pad, ink);
    }
}
