//! One standalone game WASM instance owns its own host and export namespace.
#[doc(hidden)]
#[macro_export]
macro_rules! __forge_playtest_entry_points {
    ($state:ident; $( $name:ident => $method:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?; )*) => {
        $(
            #[allow(unsafe_code)]
            #[no_mangle]
            pub extern "C" fn $name($($arg:$ty),*) $(-> $ret)? {
                $state.with(|host|host.$method($($arg),*))
            }
        )*
    }
}

/// Export a playtest C ABI from a standalone game cdylib. The symbol attributes
/// assign linker names only. Access to host-owned buffers uses safe Rust.
#[macro_export]
macro_rules! export_playtest_wasm {
    ($game:ty) => {
        ::std::thread_local! {
            static PLAYTEST: $crate::Host<$game> = $crate::Host::default();
        }
        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn abi_version()->u32 { 19 }

        $crate::__forge_playtest_entry_points!(PLAYTEST;
            forge_playtest_width => width() -> u32;
            forge_playtest_height => height() -> u32;
            forge_playtest_cell => cell(x: u32, y: u32) -> u32;
            forge_playtest_status => status() -> u32;
            forge_playtest_input => input(action: u32, pressed: u32);
            forge_playtest_advance => advance(elapsed_micros: u32);
            forge_playtest_clear_input => clear_input();
            forge_playtest_restart => restart();
            forge_playtest_snapshot => snapshot() -> u32;
            forge_playtest_snapshot_len => snapshot_len() -> u32;
            forge_playtest_trace => trace() -> u32;
            forge_playtest_trace_len => trace_len() -> u32;
            forge_playtest_trace_channels => trace_channels(mask: u32);
            forge_playtest_step => step();
            forge_playtest_set_paused => set_paused(paused: u32);
            forge_playtest_replay => replay() -> u32;
            forge_playtest_replay_len => replay_len() -> u32;
            forge_playtest_replay_reserve => replay_reserve(length: u32) -> u32;
            forge_playtest_replay_prepare => replay_prepare() -> u32;
            forge_playtest_replay_need_count => replay_need_count() -> u32;
            forge_playtest_replay_need_slot => replay_need_slot(index: u32) -> u32;
            forge_playtest_replay_need_digest => replay_need_digest(index: u32, word: u32) -> u32;
            forge_playtest_replay_asset_accept => replay_asset_accept(index: u32, asset: u32) -> u32;
            forge_playtest_replay_archive_read => replay_archive_read() -> u32;
            forge_playtest_replay_archive_accept => replay_archive_accept(generation: u32) -> u32;
            forge_playtest_replay_archive_cancel => replay_archive_cancel();
            forge_playtest_replay_finish => replay_finish() -> u32;
            forge_playtest_replay_restart => replay_restart() -> u32;
            forge_playtest_replay_step => replay_step(count: u32) -> u32;
            forge_playtest_replay_done => replay_done() -> u32;
            forge_playtest_replay_snapshot => replay_snapshot() -> u32;
            forge_playtest_replay_pose => replay_pose() -> u32;
            forge_playtest_pose_snapshot => pose_snapshot() -> u32;
            forge_playtest_pose_snapshot_len => pose_snapshot_len() -> u32;
            forge_playtest_collision_snapshot => collision_snapshot() -> u32;
            forge_playtest_collision_snapshot_len => collision_snapshot_len() -> u32;
            forge_playtest_level_snapshot => level_snapshot() -> u32;
            forge_playtest_level_snapshot_len => level_snapshot_len() -> u32;
            forge_playtest_level => level() -> u32;
            forge_playtest_level_request => level_request(slot: u32) -> u32;
            forge_playtest_level_read => level_read(request: u32) -> u32;
            forge_playtest_atlas_read => atlas_read() -> u32;
            forge_playtest_level_fail => level_fail(request: u32);
            forge_playtest_level_collider => level_collider(edge: u32) -> i32;
            forge_playtest_asset_reserve => asset_reserve(asset: u32, length: u32) -> u32;
            forge_playtest_asset_accept => asset_accept(asset: u32, request: u32) -> u32;
            forge_playtest_atlas_view => atlas_view() -> u32;
            forge_playtest_atlas_view_len => atlas_view_len() -> u32;
            forge_playtest_level_begin => level_begin(request: u32, manifest_tag: u32) -> u32;
            forge_playtest_level_manifest_word => level_manifest_word(request: u32, index: u32, word: u32) -> u32;
            forge_playtest_level_byte => level_byte(request: u32, byte: u32) -> u32;
            forge_playtest_level_prepare => level_prepare(request: u32) -> u32;
        );
    };
}
