//! Run native video drivers in a separate instance of this executable.
//! Killing a stalled capture releases the device without blocking the UI on
//! a driver read. A one-slot channel bounds the preview backlog.
use crate::{
    frame::Frame,
    process::{self, Managed},
};
use nokhwa::{
    Camera as Device, NokhwaError,
    utils::{
        ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
    },
};
use std::{
    io::{self, Read, Write},
    sync::mpsc::{self, Receiver, TryRecvError, TrySendError},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Problem {
    Missing = 2,
    Denied,
    Format,
    Unavailable,
    Disconnected,
    Timeout,
}

type Result<T> = std::result::Result<T, Problem>;
const FRESH_FOR: Duration = Duration::from_millis(750);
const START: &[u8; 4] = b"WBC1";

fn classify(error: NokhwaError) -> Problem {
    let reason = error.to_string().to_ascii_lowercase();
    if [
        "permission denied",
        "access is denied",
        "0x80070005",
        "not authorized",
    ]
    .iter()
    .any(|hint| reason.contains(hint))
    {
        Problem::Denied
    } else {
        Problem::Unavailable
    }
}

fn decode(buffer: &nokhwa::Buffer) -> Result<Frame> {
    let size = buffer.resolution();
    Frame::decode(
        size.x(),
        size.y(),
        buffer.source_frame_format(),
        buffer.buffer(),
    )
    .ok_or(Problem::Format)
}

fn open(index: CameraIndex) -> Result<(Device, Frame)> {
    use FrameFormat::*;
    // Prefer uncompressed luma when possible. Try common resolutions before
    // falling back to the first driver format supported by the decoder.
    let formats = [YUYV, NV12, MJPEG, GRAY, RAWRGB, RAWBGR];
    let mut problem = Problem::Format;
    let preferences = [(1280, 720), (640, 480)]
        .into_iter()
        .flat_map(|(w, h)| {
            [YUYV, NV12, MJPEG]
                .map(|f| RequestedFormatType::Closest(CameraFormat::new_from(w, h, f, 30)))
        })
        .chain([RequestedFormatType::None]);
    for preference in preferences {
        let request = RequestedFormat::with_formats(preference, &formats);
        let mut camera = match Device::new(index.clone(), request) {
            Ok(camera) => camera,
            Err(error) => {
                problem = classify(error);
                if problem == Problem::Denied {
                    break;
                }
                continue;
            }
        };
        let size = camera.resolution();
        if Frame::byte_len(size.x(), size.y()).is_none() {
            problem = Problem::Format;
            continue;
        }
        if let Err(error) = camera.open_stream() {
            problem = classify(error);
            if problem == Problem::Denied {
                break;
            }
            continue;
        }
        // Some drivers advertise formats with unsupported row padding or a
        // different layout. Verify the first image before committing to a mode.
        match camera
            .frame()
            .map_err(classify)
            .and_then(|buffer| decode(&buffer))
        {
            Ok(frame) => return Ok((camera, frame)),
            Err(Problem::Denied) => return Err(Problem::Denied),
            Err(error) => problem = error,
        }
    }
    Err(problem)
}

pub fn worker() -> Result<()> {
    let mut request = [0_u8; 5];
    io::stdin()
        .read_exact(&mut request)
        .map_err(|_| Problem::Unavailable)?;
    if &request[..4] != START {
        return Err(Problem::Unavailable);
    }
    // The UI keeps stdin open. If it disappears unexpectedly, exit even if
    // the native backend is stuck inside frame() and cannot observe EOF.
    thread::Builder::new()
        .spawn(|| {
            let _ = io::stdin().read(&mut [0]);
            std::process::exit(0);
        })
        .map_err(|_| Problem::Unavailable)?;

    let (send, receive) = mpsc::sync_channel(1);
    nokhwa::nokhwa_initialize(move |allowed| {
        let _ = send.try_send(allowed);
    });
    if !receive
        .recv_timeout(Duration::from_secs(25))
        .map_err(|_| Problem::Timeout)?
    {
        return Err(Problem::Denied);
    }
    let devices = nokhwa::query(ApiBackend::Auto).map_err(classify)?;
    let count = devices.len().min(u8::MAX as usize);
    if count == 0 {
        return Err(Problem::Missing);
    }
    let index = usize::from(request[4]) % count;
    let (mut camera, first) = open(devices[index].index().clone())?;
    let mut out = io::stdout().lock();
    let interval = Duration::from_millis(32);
    let mut next = Instant::now() + interval;
    let mut forward = |frame| send_frame(&mut out, index as u8, count as u8, frame);
    forward(first).map_err(|_| Problem::Disconnected)?;
    loop {
        let buffer = camera.frame().map_err(|_| Problem::Disconnected)?;
        if Instant::now() < next {
            continue;
        }
        next = Instant::now() + interval;
        if forward(decode(&buffer)?).is_err() {
            break;
        }
    }
    let _ = camera.stop_stream();
    Ok(())
}

fn send_frame(out: &mut impl Write, index: u8, count: u8, frame: Frame) -> io::Result<()> {
    let [w0, w1] = (frame.width() as u16).to_le_bytes();
    let [h0, h1] = (frame.height() as u16).to_le_bytes();
    out.write_all(&[index, count, w0, w1, h0, h1])?;
    out.write_all(frame.pixels())?;
    out.flush()
}

struct Packet {
    captured: Instant,
    index: u8,
    count: u8,
    frame: Frame,
}

fn receive(stream: &mut impl Read) -> io::Result<Packet> {
    let mut header = [0; 6];
    stream.read_exact(&mut header)?;
    let [index, count, w0, w1, h0, h1] = header;
    if index >= count {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let w = u32::from(u16::from_le_bytes([w0, w1]));
    let h = u32::from(u16::from_le_bytes([h0, h1]));
    let len = Frame::byte_len(w, h).ok_or(io::ErrorKind::InvalidData)?;
    let mut pixels = vec![0; len];
    stream.read_exact(&mut pixels)?;
    let frame = Frame::new(w, h, pixels).ok_or(io::ErrorKind::InvalidData)?;
    Ok(Packet {
        captured: Instant::now(),
        index,
        count,
        frame,
    })
}

pub struct Camera {
    child: Managed,
    frames: Receiver<Packet>,
    last_frame: Instant,
    pub index: u8,
    pub count: u8,
}

impl Camera {
    pub fn open(index: u8) -> io::Result<Self> {
        let mut child =
            Managed::spawn(process::command(&std::env::current_exe()?).arg("--capture-pipe"))?;
        child
            .0
            .stdin
            .as_mut()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .write_all(&[START[0], START[1], START[2], START[3], index])?;
        let mut stdout = child.0.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (send, frames) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("camera-pipe".into())
            .spawn(move || {
                while let Ok(packet) = receive(&mut stdout) {
                    if let Err(TrySendError::Disconnected(_)) = send.try_send(packet) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            child,
            frames,
            last_frame: Instant::now(),
            index,
            count: 0,
        })
    }

    fn check(&mut self) -> Result<()> {
        let Some(status) = self.child.0.try_wait().map_err(|_| Problem::Unavailable)? else {
            return Ok(());
        };
        let errors = [
            Problem::Missing,
            Problem::Denied,
            Problem::Format,
            Problem::Unavailable,
            Problem::Disconnected,
            Problem::Timeout,
        ];
        Err(errors
            .into_iter()
            .find(|e| Some(*e as i32) == status.code())
            .unwrap_or(Problem::Unavailable))
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        self.check()?;
        let timeout = if self.count == 0 {
            if cfg!(target_os = "macos") { 30 } else { 12 }
        } else {
            5
        };
        match self.frames.try_recv() {
            Ok(packet) if packet.captured.elapsed() < FRESH_FOR => {
                self.index = packet.index;
                self.count = packet.count;
                self.last_frame = packet.captured;
                Ok(Some(packet.frame))
            }
            Err(TryRecvError::Disconnected) => {
                self.check()?;
                Err(Problem::Disconnected)
            }
            _ if self.last_frame.elapsed() >= Duration::from_secs(timeout) => Err(Problem::Timeout),
            _ => Ok(None),
        }
    }

    pub fn fresh(&self) -> bool {
        self.count > 0 && self.last_frame.elapsed() < FRESH_FOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_yuyv_survives_capture_pipe_and_local_recognition() {
        let frame = crate::sheet::sample("0012345678").unwrap();
        let bytes: Vec<_> = frame.pixels().iter().flat_map(|&y| [y, 128]).collect();
        let buffer = nokhwa::Buffer::new(
            nokhwa::utils::Resolution::new(frame.width(), frame.height()),
            &bytes,
            FrameFormat::YUYV,
        );
        let mut wire = Vec::new();
        send_frame(&mut wire, 0, 1, decode(&buffer).unwrap()).unwrap();
        let received = receive(&mut wire.as_slice()).unwrap().frame;
        assert_eq!(received.pixels(), frame.pixels());
        let digits =
            crate::glyph::recognize(&received.gray_region(), received.region().width).unwrap();
        assert_eq!(digits.as_str(), "0012345678");
    }

    #[test]
    fn pipe_validates_header_and_rejects_incomplete_frames() {
        for header in [
            [0, 0, 64, 0, 48, 0],
            [2, 2, 64, 0, 48, 0],
            [0, 1, 255, 255, 255, 255],
        ] {
            assert_eq!(
                receive(&mut header.as_slice()).err().unwrap().kind(),
                io::ErrorKind::InvalidData
            );
        }
        let mut message = vec![1, 2, 64, 0, 48, 0];
        assert!(receive(&mut message.as_slice()).is_err());
        message.resize(6 + 64 * 48, 91);
        let packet = receive(&mut message.as_slice()).unwrap();
        assert_eq!((packet.index, packet.count), (1, 2));
        assert_eq!(packet.frame.pixels(), &[91; 64 * 48]);
    }
}
