/** Bytes per second a transfer moved over its last few seconds. */
export class TransferRate {
  private samples: { at: number; received: number }[] = [];

  constructor(private readonly window = 5000) {}

  /** `received` bytes in total at `at` milliseconds. */
  add(at: number, received: number) {
    this.samples.push({ at, received });
    while (this.samples.length > 2 && at - this.samples[1].at >= this.window)
      this.samples.shift();
  }
  /** Unknown until a second of the transfer was seen. */
  get(): number | null {
    const first = this.samples[0];
    const last = this.samples.at(-1);
    if (!first || !last || last.at - first.at < 1000) return null;
    return ((last.received - first.received) * 1000) / (last.at - first.at);
  }
  reset() {
    this.samples = [];
  }
}
