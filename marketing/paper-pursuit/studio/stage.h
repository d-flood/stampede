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
void fridge(float t) {
    float turn = ease(t, 0, 1.54);
    camera({0, 1.19, 0}, .69f - .45f * turn - .05f * t, .086f, 23, 10.8f - .48f * turn, .012f);
    begin();
    floorScene(-3.95, 0, 0, 0);
    box(shift(0, -.04, -.26), 4.46, 7.53, 3.36, .22, .12, BONE);
    box(shift(0, -3.83, 0), 4.1, .24, 3.2, .09, .04, BLACK);
    box(shift(0, -.04, 1.42), 4.36, 7.42, .18, .08, .04, BLACK);
    T front = shift(0, 0, 1.74) * tip(pi / 2);
    for (float side : {-1.f, 1.f}) {
        box(front * shift(side * 1.13, 0, -1.06), 2.22, .49, 5.34, .124, .072, BONE);
        T grip = front * shift(side * .193, .45, -.89);
        for (float y : {-1.29f, 1.29f})
            rod(grip, {0, -.24, y}, {0, 0, y}, .065, TITAN);
        rod(grip, {0, 0, -1.39}, {0, 0, 1.39}, .074, STEEL);
    }
    box(front * shift(0, 0, 2.73), 4.48, .49, 2.16, .124, .072, BONE);
    for (float x : {-1.68f, 1.68f})
        rod(front, {x, .2, 1.93}, {x, .45, 1.93}, .069, TITAN);
    rod(front, {-1.8, .45, 1.93}, {1.8, .45, 1.93}, .081, STEEL);
    T console = front * shift(1.23, .245, -1.06);
    box(console, 1.74, .012, 4.15, .065, .005, TITAN);
    box(console * shift(0, .006, 0), 1.68, .008, 4.09, .045, .003, BLACK);
    surface(1);
    screen += sw * ((sh - sw) / 2);
    sh = sw;
    box(console * shift(0, .011, -1.15), 1.59, .004, 1.59, .018, .001, SCREEN, 99);
    T ice = console * shift(0, .012, 1.08);
    box(ice, 1.54, .036, 1.84, .055, .015, RUBBER);
    box(ice * shift(0, .017, 0), 1.46, .008, 1.76, .028, .003, BLACK);
    box(ice * shift(0, .032, -.12), .46, .044, .92, .1, .02, SOOT);
    box(ice * shift(0, .087, -.81), .42, .19, .12, .035, .03, STEEL);
    rod(ice, {0, .122, -.78}, {0, .122, -.66}, .084, TITAN);
    T tray = ice * shift(0, .13, .88) * tip(-pi / 2);
    box(tray, 1.56, .084, .36, .05, .024, STEEL);
    for (int i = -6; i <= 6; i++)
        box(tray * shift(i * .108, .042, 0), .055, .008, .23, .026, .003, BLACK);
    for (int i = -1; i <= 1; i++)
        box(console * shift(.436 * i, .011, -.105), .21, .012, .046, .022, .005, i ? STEEL : LED);
    T badge = front * shift(-1.39, .29, -2.58) * yaw(-.22);
    box(badge, 1.05, .12, 1.05, .12, .036, BONE, 0);
}
void keyboard(T base) {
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
}
void closeup() {
    float w = 7.72f, h = w * sh / sw;
    T lid = tip(-.078);
    V aim = lid({(px - .5f) * w, (.5f - py) * h, .097f});
    camera(aim, angle, tilt + .078f, 13 + 8 * pw, pw * w, .001);
    begin();
    device(lid, w, h, false);
    keyboard(shift(0, 2.40f - .5f * h, .039f * h));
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
    keyboard(base);
    surface(1);
    device(shift(-2.76f - 6.1f * (1 - a), -.66f - .43f * (1 - a), 5.38) * yaw(.119f + .21f * (1 - a)) *
               rot(.09f * (1 - a)),
           3.22, 3.22 * sh / sw, false);
    surface(2);
    device(shift(3.34f + 5.2f * (1 - p), -.62f - .3f * (1 - p), 5.72f) * yaw(-.12f - .23f * (1 - p)) *
               rot(-.12f * (1 - p)),
           2.025, 2.025 * sh / sw, true);
}
