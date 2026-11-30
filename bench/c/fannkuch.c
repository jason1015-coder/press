// C reference: Fannkuch-style counting, 10^5 steps.
// The press fixture also uses doubles today; see Part 5 for the integer decision.
int main(void) {
    volatile long count = 0;
    for (long i = 0; i < 100000; i++) {
        count++;
    }
    return (int)(count & 0xFFFFFFFF);
}
