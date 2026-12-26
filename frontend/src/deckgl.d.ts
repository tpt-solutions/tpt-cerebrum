// deck.gl 8.9 ships its typings through a separate path that is not resolved
// under `moduleResolution: bundler` in this checkout. These ambient module
// declarations let the build proceed; the runtime contract is unchanged.
// The stubs are intentionally loose, so `any` is allowed in this file only.
/* eslint-disable @typescript-eslint/no-explicit-any */
declare module '@deck.gl/react' {
  const DeckGL: any;
  export default DeckGL;
}

declare module '@deck.gl/core' {
  export const OrthographicView: any;
  export const COORDINATE_SYSTEM: any;
}

declare module '@deck.gl/layers' {
  export const ScatterplotLayer: any;
  export const LineLayer: any;
  export const PolygonLayer: any;
}

declare module '@deck.gl/aggregation-layers' {
  const _default: any;
  export default _default;
}

declare module '@deck.gl/geo-layers' {
  const _default: any;
  export default _default;
}

declare module '@deck.gl/mesh-layers' {
  const _default: any;
  export default _default;
}
