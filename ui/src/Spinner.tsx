import type { ComponentProps } from "react";

const KEYFRAMES =
  "@keyframes panelui-spinner-turn{to{transform:rotate(360deg)}}" +
  Array.from({ length: 9 }, (_, rank) => {
    const on = 4 + rank * 5;
    return `@keyframes panelui-spinner-cell-${rank}{0%,${on - 3}%{opacity:.14}${on}%,${100 - on}%{opacity:1}${103 - on}%,100%{opacity:.14}}`;
  }).join("") +
  "[data-slot=spinner]{--panelui-spinner-pace:1}" +
  "@media (prefers-reduced-motion:reduce){[data-slot=spinner]{--panelui-spinner-pace:3}}";

const pace = (seconds: number) => `calc(${seconds}s * var(--panelui-spinner-pace))`;

const BAYER_3 = [
  [0, 7, 3],
  [6, 5, 2],
  [4, 1, 8],
] as const;

const SIZE_CLASSES = {
  sm: "h-3.5 w-3.5",
  md: "h-4 w-4",
  lg: "h-6 w-6",
} as const;

export interface SpinnerProps extends Omit<ComponentProps<"svg">, "children"> {
  variant?: "dither" | "ring";
  size?: "sm" | "md" | "lg";
  label?: string;
  className?: string;
}

export function Spinner({
  variant = "dither",
  size = "md",
  label = "Loading",
  className = "",
  ...props
}: SpinnerProps) {
  return (
    <svg
      role="status"
      aria-label={label}
      data-slot="spinner"
      data-variant={variant}
      viewBox="0 0 24 24"
      fill="none"
      className={`inline-block shrink-0 align-middle ${SIZE_CLASSES[size]} ${className}`.trim()}
      {...props}
    >
      <style>{KEYFRAMES}</style>
      {variant === "ring" ? (
        <>
          <circle cx="12" cy="12" r="9" stroke="currentColor" strokeWidth="2.5" opacity="0.2" />
          <g
            style={{
              transformOrigin: "12px 12px",
              animation: `panelui-spinner-turn ${pace(0.7)} linear infinite`,
            }}
          >
            <path
              d="M12 3a9 9 0 0 1 9 9"
              stroke="currentColor"
              strokeWidth="2.5"
              strokeLinecap="round"
            />
          </g>
        </>
      ) : (
        BAYER_3.flatMap((row, y) =>
          row.map((rank, x) => (
            <rect
              key={`${x}-${y}`}
              x={2 + x * 7}
              y={2 + y * 7}
              width="6"
              height="6"
              rx="1.25"
              fill="currentColor"
              style={{
                animation: `panelui-spinner-cell-${rank} ${pace(1.6)} linear infinite`,
              }}
            />
          )),
        )
      )}
    </svg>
  );
}

export default Spinner;
