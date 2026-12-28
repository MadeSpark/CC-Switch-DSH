import { describe, expect, it } from "vitest";
import { getUsageTableColumnWidths } from "@/components/usage/usageTable";

describe("getUsageTableColumnWidths", () => {
  it("fills the available width and gives the extra space to name columns by weight", () => {
    const widths = getUsageTableColumnWidths(
      [{ base: 100 }, { base: 80, grow: 1 }, { base: 60, grow: 3 }],
      960,
    );

    expect(widths).toEqual([100, 260, 600]);
    expect(widths.reduce((sum, width) => sum + width, 0)).toBe(960);
  });

  it("shares the extra space proportionally when every visible column has a fixed width", () => {
    const widths = getUsageTableColumnWidths(
      [{ base: 100 }, { base: 100 }, { base: 200 }],
      960,
    );

    expect(widths).toEqual([240, 240, 480]);
  });

  it("keeps the base widths when there is no room for extra columns", () => {
    const sizing = [
      { base: 100, grow: 1 },
      { base: 80, grow: 3 },
      { base: 60 },
    ];

    expect(getUsageTableColumnWidths(sizing, 200)).toEqual([100, 80, 60]);
    expect(getUsageTableColumnWidths(sizing, 240)).toEqual([100, 80, 60]);
  });

  it("uses the fallback width until the container has been measured", () => {
    const sizing = [{ base: 100 }, { base: 100 }];

    expect(getUsageTableColumnWidths(sizing, 0, 960)).toEqual([480, 480]);
    expect(getUsageTableColumnWidths(sizing, -1, 640)).toEqual([320, 320]);
    expect(getUsageTableColumnWidths(sizing, Number.NaN, 640)).toEqual([
      320, 320,
    ]);
  });

  it("does not let a fractional distribution leave a gap at the panel edge", () => {
    const widths = getUsageTableColumnWidths(
      [
        { base: 92, grow: 1 },
        { base: 88, grow: 3 },
      ],
      767,
    );

    expect(widths[0]).toBeGreaterThanOrEqual(92);
    expect(widths[1]).toBeGreaterThanOrEqual(88);
    expect(widths[0] + widths[1]).toBeCloseTo(767, 10);
  });

  it("ignores invalid sizing and still uses positive weights or base widths", () => {
    expect(
      getUsageTableColumnWidths(
        [
          { base: 100, grow: -2 },
          { base: 200, grow: Number.NaN },
        ],
        600,
      ),
    ).toEqual([200, 400]);
    expect(
      getUsageTableColumnWidths([{ base: Number.NaN }, { base: -20 }], 300),
    ).toEqual([150, 150]);
  });

  it("handles an empty selection and a single flexible column", () => {
    expect(getUsageTableColumnWidths([], 960)).toEqual([]);
    expect(getUsageTableColumnWidths([{ base: 92 }], 950)).toEqual([950]);
  });
});
