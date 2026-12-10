// SPDX-License-Identifier: GPL-3.0-or-later
// @components/ErrorBoundary. Phoenix renders no Discord React tree, so the boundary only passes
// its children through and wrap() hands the component back unchanged (Equicord's wrap renders
// it inside a boundary).

type Props = { children?: unknown; [k: string]: unknown };

function ErrorBoundary(props: Props): unknown {
  return props?.children ?? null;
}

ErrorBoundary.wrap = function wrap<T>(Component: T, _options?: unknown): T {
  return Component;
};

export default ErrorBoundary;
export { ErrorBoundary };
