#include "studio/studio.cpp"

extern "C" void sprite(Pixel *out, int w, int h, float phase, int paper) {
    W = w;
    H = h;
    tm = 0;
    ink = paper < 0 ? orange : papers[paper];
    camera({0, .80f, 0}, .20f, .07f, 14, 2.95f, 0);
    begin();
    facets.clear();
    rex(shift(0, 0, 0), phase, 1, 1, .15f);
    finishPaper({0, .57, 0}, 4.26f, .55);
    for (int i = 0; i < W * H; i++) {
        V a = col[i];
        // Cleared depth is 500, so nearer pixels belong to the dinosaur.
        out[i] = {clip(a.z), clip(a.y), clip(a.x), uint8_t(depth[i] < 400 ? 255 : 0)};
    }
}
