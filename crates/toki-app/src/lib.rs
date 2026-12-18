//! Cross-platform runner bridging `winit`, `toki-sim`, `toki-render`, and `toki-formats`.

use std::collections::HashSet;
use std::sync::Arc;

use toki_render::Renderer;
use toki_sim::{BattleWorld, FIXED_DT, InputState};
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
#[cfg(target_arch = "wasm32")]
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[allow(dead_code)]
enum AppEvent {
    RendererReady(Box<Renderer>),
    RendererError(String),
}

struct App {
    #[cfg(target_arch = "wasm32")]
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    world: BattleWorld,
    pressed_keys: HashSet<KeyCode>,
    last_frame: Instant,
    accumulator: f32,
    #[cfg(target_arch = "wasm32")]
    canvas_id: String,
}

impl App {
    fn new(
        #[cfg(target_arch = "wasm32")] proxy: EventLoopProxy<AppEvent>,
        #[cfg(target_arch = "wasm32")] canvas_id: String,
    ) -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            proxy,
            window: None,
            renderer: None,
            world: BattleWorld::new_training_arena(),
            pressed_keys: HashSet::new(),
            last_frame: Instant::now(),
            accumulator: 0.0,
            #[cfg(target_arch = "wasm32")]
            canvas_id,
        }
    }

    fn current_input(&self) -> InputState {
        let mut input = InputState::default();
        if self.pressed_keys.contains(&KeyCode::KeyW) {
            input.move_z += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyS) {
            input.move_z -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyD) {
            input.move_x += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyA) {
            input.move_x -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::Space) {
            input.vertical += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::ControlLeft)
            || self.pressed_keys.contains(&KeyCode::KeyC)
        {
            input.vertical -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::ShiftLeft) {
            input.boost = true;
        }
        if self.pressed_keys.contains(&KeyCode::KeyF) || self.pressed_keys.contains(&KeyCode::KeyE) {
            input.guard = true;
        }
        if self.pressed_keys.contains(&KeyCode::ArrowLeft) {
            input.camera_yaw_delta += 1.8 * FIXED_DT;
        }
        if self.pressed_keys.contains(&KeyCode::ArrowRight) {
            input.camera_yaw_delta -= 1.8 * FIXED_DT;
        }
        input
    }

    fn step_simulation(&mut self) {
        let now = Instant::now();
        let frame_dt = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.accumulator += frame_dt;

        while self.accumulator >= FIXED_DT {
            let input = self.current_input();
            self.world.step(&input);
            self.accumulator -= FIXED_DT;
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        #[allow(unused_mut)]
        let mut attrs = WindowAttributes::default()
            .with_title("Toki-Toki Engine — DBXV2 Battle Prototype")
            .with_inner_size(LogicalSize::new(1280, 720));

        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::JsCast;
            use winit::platform::web::WindowAttributesExtWebSys;

            let web_window = web_sys::window().expect("browser window unavailable");
            let document = web_window.document().expect("browser document unavailable");
            let canvas = document
                .get_element_by_id(&self.canvas_id)
                .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
                .expect("target canvas element not found");

            attrs = attrs.with_canvas(Some(canvas));
        }

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create application window"),
        );
        self.window = Some(Arc::clone(&window));

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        #[cfg(not(target_arch = "wasm32"))]
        {
            match pollster::block_on(Renderer::new(Arc::clone(&window), width, height)) {
                Ok(renderer) => {
                    self.renderer = Some(renderer);
                    window.request_redraw();
                }
                Err(err) => {
                    log::error!("WebGPU initialization failed: {err}");
                    event_loop.exit();
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            let proxy = self.proxy.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match Renderer::new(Arc::clone(&window), width, height).await {
                    Ok(renderer) => {
                        let _ = proxy.send_event(AppEvent::RendererReady(Box::new(renderer)));
                    }
                    Err(err) => {
                        let _ = proxy.send_event(AppEvent::RendererError(err));
                    }
                }
            });
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::RendererReady(mut renderer) => {
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    if size.width > 0 && size.height > 0 {
                        renderer.resize(size.width, size.height);
                    }
                    window.request_redraw();
                }
                self.renderer = Some(*renderer);
            }
            AppEvent::RendererError(err) => {
                log::error!("WebGPU initialization failed: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        ..
                    },
                ..
            } => {
                match state {
                    ElementState::Pressed => {
                        self.pressed_keys.insert(code);
                        #[cfg(not(target_arch = "wasm32"))]
                        if code == KeyCode::Escape {
                            event_loop.exit();
                        }
                    }
                    ElementState::Released => {
                        self.pressed_keys.remove(&code);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.step_simulation();

                if let Some(renderer) = &mut self.renderer {
                    renderer.render(&self.world);
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

/// Launches the native desktop window.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_native() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // Probe local orig/data.cpk header if present so asset pipeline readiness is visible on boot.
    if let Ok(mut file) = std::fs::File::open("orig/data.cpk") {
        use std::io::Read;
        let mut header_buf = [0u8; 64];
        if let Ok(n) = file.read(&mut header_buf) {
            match toki_formats::cpk::CpkHeader::parse(&header_buf[..n]) {
                Ok(hdr) => log::info!(
                    "Detected orig/data.cpk (header packet: {} bytes, @UTF {})",
                    hdr.header_packet_size,
                    if hdr.utf_encrypted { "encrypted" } else { "plaintext" }
                ),
                Err(err) => log::warn!("Found orig/data.cpk, but header parse failed: {err}"),
            }
        }
    }

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to build event loop");
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("event loop error");
}

/// Launches the WebGPU battle viewport bound to the given HTML `<canvas>` id.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn start(canvas_id: &str) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| JsValue::from_str(&format!("failed to create event loop: {e}")))?;
    let proxy = event_loop.create_proxy();
    let app = App::new(proxy, canvas_id.to_owned());

    use winit::platform::web::EventLoopExtWebSys;
    event_loop.spawn_app(app);
    Ok(())
}

/// Validates the leading bytes of a Xenoverse 2 `.cpk` archive from the browser
/// (e.g. a 64 KiB slice of `data.cpk`) and returns a human-readable header summary.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn inspect_cpk_header(header_bytes: &[u8]) -> Result<String, JsValue> {
    let header = toki_formats::cpk::CpkHeader::parse(header_bytes)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;
    Ok(format!(
        "CPK valid • header packet: {} bytes • @UTF table {}",
        header.header_packet_size,
        if header.utf_encrypted {
            "encrypted"
        } else {
            "plaintext"
        }
    ))
}
