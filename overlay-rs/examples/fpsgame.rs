//! GPU-bound stand-in for the game, to measure what the overlay costs in FPS.
//! Borderless fullscreen GL window, vsync off, a heavy full-screen fragment shader.
//! Prints "fps <n>" once per second on stdout (and to FPS_OUT if set).
//! FPSGAME_ITERS = shader loop count (default 300), FPSGAME_SECS = run time (default 30).
use eframe::egui;
use eframe::egui_glow::glow::{self, HasContext};
use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

struct Game {
    prog: glow::Program,
    vao: glow::VertexArray,
    frames: u32,
    t0: Instant,
    start: Instant,
    secs: f32,
    out: Option<std::fs::File>,
}

const VS: &str = "#version 330\nconst vec2 v[3]=vec2[3](vec2(-1,-1),vec2(3,-1),vec2(-1,3));\nvoid main(){gl_Position=vec4(v[gl_VertexID],0,1);}";
const FS: &str = "#version 330\nuniform float t;uniform int iters;out vec4 c;\nvoid main(){vec2 p=gl_FragCoord.xy/900.0;float a=0.0;\nfor(int i=0;i<iters;i++){p=vec2(sin(p.x*1.7+t+a),cos(p.y*1.3-t))+p*0.5;a+=dot(p,p)*0.01;}\nc=vec4(fract(a),fract(a*0.7),fract(a*0.3),1);}";

impl eframe::App for Game {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        let (prog, vao) = (self.prog, self.vao);
        let t = self.start.elapsed().as_secs_f32();
        let iters: i32 = std::env::var("FPSGAME_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let cb = egui::PaintCallback {
                rect: ui.max_rect(),
                callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_i, p| unsafe {
                    let gl = p.gl();
                    gl.use_program(Some(prog));
                    gl.uniform_1_f32(gl.get_uniform_location(prog, "t").as_ref(), t);
                    gl.uniform_1_i32(gl.get_uniform_location(prog, "iters").as_ref(), iters);
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                })),
            };
            ui.painter().add(cb);
        });
        self.frames += 1;
        let dt = self.t0.elapsed().as_secs_f32();
        if dt >= 1.0 {
            let line = format!("fps {:.1}", self.frames as f32 / dt);
            println!("{line}");
            if let Some(f) = self.out.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
            self.frames = 0;
            self.t0 = Instant::now();
        }
        if self.start.elapsed().as_secs_f32() > self.secs {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        // FPSGAME_WINDOW="x,y,w,h": small window (self-test); default borderless fullscreen
        viewport: match std::env::var("FPSGAME_WINDOW").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<_>>()) {
            Some(r) if r.len() == 4 => egui::ViewportBuilder::default()
                .with_title("fpsgame")
                .with_position([r[0], r[1]])
                .with_inner_size([r[2], r[3]])
                .with_decorations(false),
            _ => egui::ViewportBuilder::default().with_title("fpsgame").with_fullscreen(true),
        },
        vsync: false,
        ..Default::default()
    };
    eframe::run_native(
        "fpsgame",
        opts,
        Box::new(|cc| {
            let gl = cc.gl.as_ref().expect("glow").clone();
            unsafe {
                let prog = gl.create_program().unwrap();
                for (kind, src) in [(glow::VERTEX_SHADER, VS), (glow::FRAGMENT_SHADER, FS)] {
                    let sh = gl.create_shader(kind).unwrap();
                    gl.shader_source(sh, src);
                    gl.compile_shader(sh);
                    assert!(gl.get_shader_compile_status(sh), "{}", gl.get_shader_info_log(sh));
                    gl.attach_shader(prog, sh);
                }
                gl.link_program(prog);
                assert!(gl.get_program_link_status(prog), "{}", gl.get_program_info_log(prog));
                let vao = gl.create_vertex_array().unwrap();
                let secs = std::env::var("FPSGAME_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0);
                let out = std::env::var("FPS_OUT").ok().and_then(|p| std::fs::File::create(p).ok());
                Ok(Box::new(Game { prog, vao, frames: 0, t0: Instant::now(), start: Instant::now(), secs, out }))
            }
        }),
    )
}
