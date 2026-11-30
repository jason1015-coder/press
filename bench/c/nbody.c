// C reference: nbody, 100 steps
#include <math.h>
#define G 6.674e-11
#define DT 0.01
#define STEPS 100

int main() {
    volatile double px = 0.0, py = 0.0, vx = 0.0, vy = 1.0;
    volatile double m = 5.972e24;
    
    for (int i = 0; i < STEPS; i++) {
        double dx = 1.0 - px;
        double dy = 0.0 - py;
        double r2 = dx*dx + dy*dy;
        double r3 = r2 * r2 * r2;
        double fx = G * m * dx / r3;
        double fy = G * m * dy / r3;
        vx += fx * DT;
        vy += fy * DT;
        px += vx * DT;
        py += vy * DT;
    }
    return (int)(((long)(px + py)) & 0xFFFFFFFF);
}
