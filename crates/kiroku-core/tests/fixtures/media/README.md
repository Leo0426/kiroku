合成测试视频使用纯色色块和静音立体声。MP4 与 MKV 另含一条 Sample 字幕。无需安装 FFmpeg 即可运行测试。需要重新生成时运行以下命令。

```sh
printf '1\n00:00:00,000 --> 00:00:01,000\nSample\n' > sample.srt
ffmpeg -f lavfi -i color=c=black:s=640x360:r=24:d=3 -f lavfi -i anullsrc=r=48000:cl=stereo -i sample.srt -t 3 -c:v libx264 -c:a aac -c:s mov_text -metadata:s:a:0 language=eng -metadata:s:s:0 language=zho sample.mp4
ffmpeg -f lavfi -i color=c=blue:s=1280x720:r=25:d=1 -i sample.mp4 -map 0:v -map 1:a -map 1:s -c:v libx264 -preset ultrafast -threads 1 -c:a copy -c:s srt sample.mkv
ffmpeg -f lavfi -i color=c=black:s=320x240:r=25:d=1 -f lavfi -i anullsrc=r=48000:cl=stereo -t 1 -threads 1 -c:v wmv2 -c:a wmav2 -b:a 32k sample.wmv
ffmpeg -f lavfi -i color=c=black:s=320x240:r=25:d=2 -f lavfi -i anullsrc=r=48000:cl=stereo -t 2 -threads 1 -c:v libx264 -c:a aac sample.ts
```
