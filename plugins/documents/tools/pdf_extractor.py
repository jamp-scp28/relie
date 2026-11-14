"""Extracts a PDF's text (a local path or a URL) to .text/<name>.txt next to the PDF, page by page.

The text lives beside its PDF (library/<folder>/.text/, or downloads/.text/ for a fresh download) so it moves with
it; Relie indexes it for Library search and adopts downloads/.text/ files once their PDF is filed.

Usage (from the workspace root):  python pdf_extractor.py <url_or_path>
"""
import sys
import os
import requests
import pymupdf
import json

def process_pdf(source, output_name=None):
    os.makedirs("downloads", exist_ok=True)
    
    # 1. Obtain PDF (from URL or local path)
    if source.startswith("http://") or source.startswith("https://"):
        filename = output_name or source.split("/")[-1].split("?")[0]
        if not filename.endswith(".pdf"):
            filename += ".pdf"
        local_pdf_path = os.path.join("downloads", filename)
        
        print(f"Downloading from URL: {source} -> {local_pdf_path}...")
        headers = {'User-Agent': 'Mozilla/5.0'}
        r = requests.get(source, headers=headers)
        r.raise_for_status()
        with open(local_pdf_path, "wb") as f:
            f.write(r.content)
    else:
        local_pdf_path = source
        filename = os.path.basename(source)
        if not os.path.exists(local_pdf_path):
            raise FileNotFoundError(f"File not found: {local_pdf_path}")
            
    # 2. Extract Text with PyMuPDF
    print(f"Extracting text from: {local_pdf_path}...")
    doc = pymupdf.open(local_pdf_path)
    total_pages = len(doc)
    
    extracted_text = []
    for i, page in enumerate(doc):
        text = page.get_text()
        extracted_text.append(f"--- PAGE {i+1} of {total_pages} ---\n{text}")
        
    full_text = "\n\n".join(extracted_text)
    txt_filename = os.path.splitext(filename)[0] + ".txt"
    # beside the PDF when it's in the workspace; a PDF elsewhere on disk keeps its folder clean (downloads/.text/)
    pdf_dir = os.path.dirname(os.path.abspath(local_pdf_path))
    inside = os.path.commonpath([pdf_dir, os.getcwd()]) == os.getcwd() if os.path.splitdrive(pdf_dir)[0].lower() == os.path.splitdrive(os.getcwd())[0].lower() else False
    text_dir = os.path.join(pdf_dir if inside else "downloads", ".text")
    os.makedirs(text_dir, exist_ok=True)
    txt_path = os.path.join(text_dir, txt_filename)
    
    with open(txt_path, "w", encoding="utf-8") as f:
        f.write(full_text)
        
    result = {
        "pdf_path": os.path.abspath(local_pdf_path),
        "txt_path": os.path.abspath(txt_path),
        "total_pages": total_pages,
        "char_count": len(full_text),
        "preview": full_text[:500]
    }
    
    print(json.dumps(result, indent=2))
    return result

if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Usage: python pdf_extractor.py <url_or_path> [output_name]")
        sys.exit(1)
        
    src = sys.argv[1]
    out = sys.argv[2] if len(sys.argv) > 2 else None
    process_pdf(src, out)
