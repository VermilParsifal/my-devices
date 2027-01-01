// Offline size model only. No device access, flash routines or firmware linkage.
// Positions use 1/4 key spacing. Caller supplies a monotonic 10 ms tick.
typedef unsigned char u8;
typedef unsigned short u16;
typedef struct { u8 c[3]; } RGB;
typedef struct { u8 x, y; } Point;
typedef struct { u16 age; u8 key; RGB color; } Hit;
enum { BREATH, RIPPLE, SHADOW, FLOOD };
enum { KEYS = 126, STRIP = 19, LEDS = KEYS + 2*STRIP, LIMIT = 16 };
typedef struct {
    RGB base, palette[12];
    u8 mode, count, cursor, brightness, radius, speed, random;
    u16 attack, decay, period, phase;
    unsigned seed;
    Hit hits[LIMIT];
    u8 used;
} State;
State state;
RGB output[LEDS];

static void pop(State *s) {
    if (s->mode == FLOOD) s->base = s->hits[0].color;
    --s->used;
    for (unsigned i = 0; i < s->used; ++i) s->hits[i] = s->hits[i+1];
}

// Valid settings require a nonempty palette and nonzero timing values.
void press(State *s, u8 key) {
    if (s->mode == BREATH || key >= KEYS) return;
    if (s->used == LIMIT) pop(s);
    RGB color = s->palette[s->cursor];
    if (++s->cursor >= s->count) s->cursor = 0;
    if (s->random) {
        s->seed = s->seed * 1664525u + 1013904223u;
        unsigned i = ((s->seed >> 16) * 3u) >> 16;
        color = (RGB){{0,0,0}};
        color.c[i] = 255;
        color.c[i==2 ? 0 : i+1] = s->seed >> 24;
    }
    s->hits[s->used++] = (Hit){0, key, color};
}

static RGB blend(RGB a, RGB b, unsigned weight) {
    for (int j = 0; j < 3; ++j)
        a.c[j] = (a.c[j]*(256-weight) + b.c[j]*weight + 128) >> 8;
    return a;
}

// Side LEDs follow the same fronts. Independent mode leaves their buffer alone.
// Positions: key matrix first, then left and right strips from top to bottom.
void tick(State *s, const Point *pos, RGB *out, u8 linked) {
    const RGB black = {{0,0,0}};
    RGB bg = s->base;
    if (s->mode == BREATH) {
        unsigned t = s->phase * 512u / s->period;
        bg = blend(black, s->palette[s->cursor], t > 256 ? 512-t : t);
        if (++s->phase >= s->period) {
            s->phase = 0;
            if (++s->cursor >= s->count) s->cursor = 0;
        }
    }
    // Compute timing once per event, not once per LED.
    u16 parameter[LIMIT];
    unsigned gain = s->brightness*256u/100;
    for (int j = 0; j < s->used; ++j) {
        unsigned age = s->hits[j].age;
        if (s->mode == SHADOW) {
            parameter[j] = age < s->attack ? age*256u/s->attack :
                (s->attack+s->decay-age)*256u/s->decay;
        } else {
            parameter[j] = age*s->speed/25;
        }
    }
    // A full-board shadow has the same intensity everywhere.
    if (!s->used || (s->mode == SHADOW && !s->radius)) {
        unsigned best = 0;
        RGB c = bg;
        for (int j = 0; j < s->used; ++j) {
            if (parameter[j] >= best) {
                best = parameter[j];
                c = s->hits[j].color;
            }
        }
        RGB solid = blend(black, blend(bg,c,best), gain);
        for (int i = 0; i < (linked ? LEDS : KEYS); ++i) out[i] = solid;
        goto advance;
    }
    for (int i = 0; i < (linked ? LEDS : KEYS); ++i) {
        RGB c = bg;
        unsigned best = 0;
        for (int j = s->used - 1; j >= 0; --j) {
            const Hit *h = &s->hits[j];
            Point p = pos[h->key];
            int dx = p.x-pos[i].x, dy = p.y-pos[i].y;
            int d2 = dx*dx + dy*dy;
            if (s->mode != FLOOD && s->radius && d2 > 16*s->radius*s->radius) continue;
            unsigned w;
            if (s->mode == SHADOW) {
                w = parameter[j];
            } else {
                int r = parameter[j];
                if (s->mode == FLOOD) {
                    if (d2 <= r*r) { c = h->color; break; }
                    continue;
                }
                if (d2 > (r+6)*(r+6) || (r>6 && d2 < (r-6)*(r-6))) continue;
                int d = r>6 ? r-6 : 0;
                while (d*d < d2) ++d;
                w = 256 - 40*(d>r ? d-r : r-d);
            }
            if (w > best) {
                best = w;
                c = h->color;
                if (w == 256) break;
            }
        }
        if (s->mode == SHADOW || s->mode == RIPPLE) c = blend(bg,c,best);
        out[i] = blend(black,c,gain);
    }
advance:
    for (int j = 0; j < s->used; ++j) ++s->hits[j].age;
    while (s->used && (s->mode == SHADOW ?
        s->hits[0].age >= s->attack+s->decay : s->hits[0].age*s->speed >= 2600)) pop(s);
}

#ifdef EMULATOR
// Minimal software helpers for an isolated, freestanding Thumb test.
void __aeabi_memcpy(void *dst, const void *src, unsigned n) {
    u8 *d = dst;
    const u8 *p = src;
    while (n--) *d++ = *p++;
}
unsigned __aeabi_uidiv(unsigned a, unsigned b) {
    unsigned q = 0;
    for (int i = 31; i >= 0; --i) {
        if ((a >> i) >= b) {
            a -= b << i;
            q |= 1u << i;
        }
    }
    return q;
}
_Static_assert(sizeof(State)==160, "Check test memory layout");
#endif

#ifdef HOST_TEST
#include <assert.h>
int main(void) {
    Point p[LEDS] = {{4,0},{8,0},{84,20}};
    for (int i=0; i<STRIP; ++i) {
        p[KEYS+i] = (Point){0, i*20/(STRIP-1)};
        p[KEYS+STRIP+i] = (Point){88, i*20/(STRIP-1)};
    }
    for (int mode = 0; mode <= FLOOD; ++mode) {
        State s = {.mode=mode,.brightness=50,.speed=10,.period=120,.attack=10,
                   .decay=15,.count=2,.palette={{{255,0,0}},{{0,255,0}}}};
        output[KEYS].c[0]=77;
        tick(&s,p,output,0);
        assert(output[KEYS].c[0]==77);
        s.phase=0;
        press(&s,0);
        tick(&s,p,output,1);
        if (mode == RIPPLE || mode == FLOOD) assert(output[0].c[0]==128 && !output[2].c[0]);
        for (int t=1; t<=300; ++t) {
            tick(&s,p,output,1);
            if (t==10 && mode!=BREATH) {
                assert(output[1].c[0]==128 && output[KEYS].c[0]==128);
                if (mode!=SHADOW) assert(!output[LEDS-1].c[0]);
            }
            assert(output[1].c[0]==output[KEYS].c[0]);
            if (t==60 && mode==BREATH) assert(output[0].c[0]==128);
        }
        assert(!s.used);
        assert(output[LEDS-1].c[0]==output[2].c[0]);
        if (mode!=BREATH) assert(output[2].c[0]==(mode==FLOOD ? 128 : 0));
        for (int k=0;k<32;++k) press(&s,k);
        assert(s.used==(mode==BREATH ? 0 : LIMIT));
    }
}
#endif
