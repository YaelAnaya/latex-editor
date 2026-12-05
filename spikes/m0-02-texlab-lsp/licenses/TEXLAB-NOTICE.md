# TexLab — third-party notice (bundled sidecar)

The application bundles **TexLab** as a separate executable (sidecar). It runs as its own process and talks to the application only over stdio using the Language Server Protocol (JSON-RPC). That is mere aggregation, so the application itself is not a derivative work of TexLab (ADR-0013).

- Component: TexLab, https://github.com/latex-lsp/texlab
- Version: 5.26.0, tag `v5.26.0`, commit `45c3ced6790b508a12a2aab1938e58023173017e`
- License: GNU General Public License v3.0, full text in [`texlab-LICENSE.txt`](texlab-LICENSE.txt)
- Binaries: official release assets, verified by SHA-256 (see `scripts/fetch-texlab.sh`)

## Source code offer

The complete corresponding source code of the bundled TexLab binary is available at
https://github.com/latex-lsp/texlab/tree/45c3ced6790b508a12a2aab1938e58023173017e
and as a source archive at
https://github.com/latex-lsp/texlab/archive/45c3ced6790b508a12a2aab1938e58023173017e.tar.gz.
For at least three years after distributing a given application release, the
distributor will also provide that source on request, at no charge beyond the
cost of physical media.

Packaging rule for M9: ship this notice and the license text inside the app bundle (e.g. `Resources/licenses/`), and show both from an "Open-source licenses" screen.
