float pw, px, py, angle, tilt;
Pixel *panes[3];
int sizes[6];
extern "C" void pose(float w, float x, float y, float a, float t) {
    pw = w;
    px = x;
    py = y;
    angle = a;
    tilt = t;
}
extern "C" void pane(int n, Pixel *img, int w, int h) {
    panes[n] = img;
    sizes[2 * n] = w;
    sizes[2 * n + 1] = h;
}
void surface(int i) {
    screen = panes[i];
    sw = sizes[2 * i];
    sh = sizes[2 * i + 1];
}
void closeup() {
    camera({}, 0, 0, 16, 6, .001);
    begin();
    float w = pw / 180.f, l = w * sh / sw;
    device(shift((px - 540) / 180.f, (675 - py) / 180.f, 0) * yaw(angle) * tip(tilt), w, l, false);
}
void family(float t) {
    float u = ease(t, 1.43, 2.85), a = ease(t, 1.65, 2.62), p = ease(t, 2.32, 3.16);
    float drift = ease(t, 2.98, 6);
    camera({0, .58f, .3f}, -.09f + .1f * u + .055f * drift, .103f - .044f * u, 22,
           9.2f + 4.08f * u - .24f * drift, .009f);
    begin();
    surface(0);
    T base =
        shift(.04f + .17f * u, -.8f + .55f * u - .74f * sq(1 - ease(t, 0, .64)), 0) * yaw(-.16f + .023f * t);
    device(base * tip(-.078), 7.72, 7.72 * sh / sw, false);
    T deck = base * shift(0, -2.56, 2.26);
    box(deck, 8.04, .114, 4.42, .18, .05, TITAN);
    box(deck * shift(0, .047, -.62), 7.45, .05, 2.69, .09, .017, BLACK);
    auto key = [&](int j, float x, float span, int n = -1) {
        box(deck * shift((x + span * .5f - 7) * .523, .091, (j - 2) * .505 - .62), span * .523 - .04, .059,
            .458, .044, .013, n == 0 ? EMBER : RUBBER, n, .011, 4);
    };
    for (int k = 0; k < 12; k++)
        key(0, k, 1, k > 0 && k < 9 ? 26 + k : -1);
    key(0, 12, 2);
    key(1, 0, 1.5);
    for (int k = 0; k < 12; k++)
        key(1, 1.5 + k, 1, k < 10 ? k + 1 : -1);
    key(1, 13.5, .5);
    key(2, 0, 1.8);
    for (int k = 0; k < 10; k++)
        key(2, 1.8 + k, 1, k < 9 ? k + 11 : -1);
    key(2, 11.8, 2.2);
    key(3, 0, 2.3);
    for (int k = 0; k < 9; k++)
        key(3, 2.3 + k, 1, k < 7 ? k + 20 : -1);
    key(3, 11.3, 2.7);
    for (int k = 0; k < 4; k++)
        key(4, k, 1, k == 2 ? 0 : -1);
    key(4, 4, 6);
    for (int k = 10; k < 14; k++)
        key(4, k, 1);
    rod(base, {-3.58, -2.49, .068}, {3.58, -2.49, .068}, .081, BLACK);
    box(deck * shift(0, .058, 1.38), 2.86, .01, 1.32, .085, .002, SOOT);
    surface(1);
    device(shift(-2.76f - 6.1f * (1 - a), -.66f - .43f * (1 - a), 5.38) * yaw(.119f + .21f * (1 - a)) *
               rot(.09f * (1 - a)),
           3.22, 3.22 * sh / sw, false);
    surface(2);
    device(shift(3.34f + 5.2f * (1 - p), -.62f - .3f * (1 - p), 5.72f) * yaw(-.12f - .23f * (1 - p)) *
               rot(-.12f * (1 - p)),
           2.025, 2.025 * sh / sw, true);
}
