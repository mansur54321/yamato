import os,sys,json,base64,urllib.request,urllib.error
src,prompt,out=sys.argv[1],sys.argv[2],sys.argv[3]
key=os.environ.get("GEMINI_API_KEY")
if not key: sys.exit("GEMINI_API_KEY is not set: export your Gemini API key before running this script")
img=base64.b64encode(open(src,'rb').read()).decode()
body={"contents":[{"parts":[{"inlineData":{"mimeType":"image/png","data":img}},{"text":prompt}]}],
      "generationConfig":{"responseModalities":["IMAGE"],"imageConfig":{"aspectRatio":"21:9","imageSize":"4K"}}}
req=urllib.request.Request("https://generativelanguage.googleapis.com/v1beta/models/gemini-3-pro-image:generateContent",
    data=json.dumps(body).encode(),headers={"Content-Type":"application/json","x-goog-api-key":key})
try: d=json.load(urllib.request.urlopen(req,timeout=300))
except urllib.error.HTTPError as e: print("HTTP",e.code,e.read().decode()[:400]); sys.exit(1)
for c in d.get("candidates",[]):
    for p in c.get("content",{}).get("parts",[]):
        if "inlineData" in p: open(out,"wb").write(base64.b64decode(p["inlineData"]["data"])); print("saved"); sys.exit(0)
print("no image", json.dumps(d)[:300]); sys.exit(1)
