//! The raster engine's program, as in hadal, so that one build makes all of this spike's programs.

fn main() -> std::process::ExitCode {
    port_harness::adapter::adapter_main_checked::<abyss_hadal_port_raster::RasterPort, _>(
        abyss_hadal_adapter_raster::RasterEngine::from_args,
    )
}
