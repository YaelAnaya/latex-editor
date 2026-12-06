/** Equation builder helpers (pure, no DOM): wrappers and package warnings (TRD §7). */

export type EquationWrapper = "inline" | "display" | "equation";

export function wrapEquation(latex: string, wrapper: EquationWrapper): string {
  const body = latex.trim();
  switch (wrapper) {
    case "inline":
      return `\\(${body}\\)`;
    case "display":
      return `\\[\n${body}\n\\]`;
    case "equation":
      return `\\begin{equation}\n${body}\n\\end{equation}`;
  }
}

/** Commands/environments that need amsmath (or amssymb). Warn, never insert the package. */
const AMSMATH = /\\(begin\{(p|b|B|v|V|small)?matrix\}|begin\{(align|aligned|gather|cases|split)\*?\}|text\{|dfrac|tfrac|binom|operatorname|iint|iiint|boxed)/;
const AMSSYMB = /\\(mathbb|mathfrak|leqslant|geqslant|varnothing|nexists|blacksquare|therefore|because)\b/;

export function requiredPackages(latex: string): string[] {
  const out: string[] = [];
  if (AMSMATH.test(latex)) out.push("amsmath");
  if (AMSSYMB.test(latex)) out.push("amssymb");
  return out;
}

/**
 * MathLive leaves `\placeholder{}` for empty slots in every format except
 * `latex-without-placeholders`, which in turn does not expand MathLive macros
 * (`\exponentialE`, `\differentialD`…). The product reads `latex-expanded` and blocks
 * Accept while a placeholder remains, instead of silently inserting an empty group.
 */
export function hasPlaceholder(latex: string): boolean {
  return /\\placeholder\b/.test(latex);
}
